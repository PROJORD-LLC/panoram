//! Whisper (speech to text) on the graphics card, on Panoram's own engine. The weights stay at
//! half precision, which is the precision Whisper was trained and published in (Hugging Face's
//! 32-bit file only widens them, so nothing is lost; [`to_half`] refuses any value that isn't
//! exactly a half). Arithmetic is 32-bit throughout.
//!
//! The decoder keeps every earlier token's keys and values, so each new token costs one row of
//! work instead of re-running the whole sentence.

use anyhow::{anyhow, bail, Context, Result};
use std::collections::HashMap;
use std::path::Path;
use wgpu::util::DeviceExt;

const SHADERS: &str = include_str!(concat!(env!("OUT_DIR"), "/speech.wgsl"));
const ENTRIES: [&str; 12] = ["mm", "layer_norm", "softmax", "columns", "embed", "mv", "mm_sum", "best", "attend", "attend_sum", "flash", "mm_big"];
const MM: usize = 0;
const LN: usize = 1;
const SOFTMAX: usize = 2;
const COLUMNS: usize = 3;
const EMBED: usize = 4;
const MV: usize = 5;
const MM_SUM: usize = 6;
const BEST: usize = 7;
const ATTEND: usize = 8;
const ATTEND_SUM: usize = 9;
const FLASH: usize = 10;
const MM_BIG: usize = 11;
/// Most keys the one-workgroup attention (attend) takes.
const ATTEND_KEYS: usize = 1536;
/// Workgroups a product should have at least (the card has 48 groups of processors here); fewer
/// and its sums are split, up to MAX_SPLITS ways.
const ENOUGH_GROUPS: u32 = 96;
const MAX_SPLITS: u32 = 8;
/// Room for split sums, in numbers.
const SCRATCH: usize = 4 << 20;
/// Most rows the one-row kernel (mv) takes.
const MV_ROWS: usize = 4;
/// Threads per output in `mv` that the startup check tries (MV_LANES in speech.wgsl).
const MV_CHOICES: [u32; 4] = [4, 8, 16, 32];

const BIAS: u32 = 1;
const GELU_ERF: u32 = 2;
const GELU_TANH: u32 = 4;
const ACCUMULATE: u32 = 8;
const CAUSAL: u32 = 16;

/// Bytes between two calls' parameters (the largest alignment a card may ask for).
const PARAM_STRIDE: u64 = 256;
const MAX_CALLS: usize = 256;

/// The model's shape, from its config.json.
#[derive(Clone, Debug)]
pub struct Shape {
    pub n_mels: usize,
    pub width: usize,
    pub heads: usize,
    pub enc_layers: usize,
    pub dec_layers: usize,
    pub vocab: usize,
    pub audio_ctx: usize,
    pub text_ctx: usize,
}

impl Shape {
    pub fn from_config(text: &str) -> Result<Shape> {
        let v: serde_json::Value = serde_json::from_str(text)?;
        let n = |k: &str| v[k].as_u64().map(|x| x as usize).ok_or_else(|| anyhow!("config.json has no {k}"));
        Ok(Shape {
            n_mels: n("num_mel_bins")?,
            width: n("d_model")?,
            heads: n("encoder_attention_heads")?,
            enc_layers: n("encoder_layers")?,
            dec_layers: n("decoder_layers")?,
            vocab: n("vocab_size")?,
            audio_ctx: n("max_source_positions")?,
            text_ctx: n("max_target_positions")?,
        })
    }
}

/// The parameter block every kernel takes (see speech.wgsl).
#[repr(C)]
#[derive(Clone, Copy, Default)]
struct P {
    m: u32,
    n: u32,
    k: u32,
    batch: u32,
    a_off: u32,
    a_bs: u32,
    a_ms: u32,
    a_ks: u32,
    b_off: u32,
    b_bs: u32,
    b_ks: u32,
    b_ns: u32,
    c_off: u32,
    c_bs: u32,
    c_ms: u32,
    c_ns: u32,
    bias_off: u32,
    flags: u32,
    bh: u32,
    extra: u32,
    scale: f32,
    eps: f32,
    splits: u32,
    pad1: u32,
}

impl P {
    fn bytes(&self) -> [u8; 96] {
        let mut out = [0u8; 96];
        let words: [u32; 24] = [
            self.m, self.n, self.k, self.batch, self.a_off, self.a_bs, self.a_ms, self.a_ks, self.b_off, self.b_bs,
            self.b_ks, self.b_ns, self.c_off, self.c_bs, self.c_ms, self.c_ns, self.bias_off, self.flags, self.bh,
            self.extra, self.scale.to_bits(), self.eps.to_bits(), self.splits, self.pad1,
        ];
        for (i, w) in words.iter().enumerate() {
            out[i * 4..i * 4 + 4].copy_from_slice(&w.to_le_bytes());
        }
        out
    }
}

/// A buffer, by its index in `Speech::bufs`.
type B = usize;

/// A layer's weights: the half-precision matrix [out][in] and where its bias is in `small`.
#[derive(Clone, Copy)]
struct Lin {
    w: B,
    bias: Option<u32>,
    outs: u32,
    ins: u32,
}

struct Attn {
    q: Lin,
    k: Lin,
    v: Lin,
    o: Lin,
}

struct Block {
    ln1: u32,
    attn: Attn,
    cross: Option<(u32, Attn)>,
    ln2: u32,
    fc1: Lin,
    fc2: Lin,
}

/// One call to make: kernel, buffers bound (input, half weights, 32-bit second input, small
/// numbers, output), parameters and workgroups.
#[derive(Clone)]
struct Call {
    entry: usize,
    binds: [B; 5],
    p: P,
    groups: (u32, u32, u32),
}

pub struct Speech {
    /// The card ran out of memory since this was set up: its results can't be trusted.
    out_of_memory: std::sync::Arc<std::sync::atomic::AtomicBool>,
    device: wgpu::Device,
    queue: wgpu::Queue,
    pub adapter: String,
    pipelines: Vec<wgpu::ComputePipeline>,
    module: wgpu::ShaderModule,
    pipeline_layout: wgpu::PipelineLayout,
    /// Threads per output in `mv`, and its pipeline.
    mv_lanes: u32,
    mv_entry: usize,
    /// Products with at least this many rows (and unsplit) use mm_big; u32::MAX for none.
    big_rows: u32,
    layout: wgpu::BindGroupLayout,
    params: wgpu::Buffer,
    bufs: Vec<wgpu::Buffer>,
    groups: HashMap<[B; 5], wgpu::BindGroup>,
    staging: wgpu::Buffer,
    pub shape: Shape,
    gelu: u32,
    // Weights.
    small: B,
    conv1: Lin,
    conv2: Lin,
    enc: Vec<Block>,
    enc_ln: u32,
    dec: Vec<Block>,
    dec_ln: u32,
    tokens_table: B,
    // Values.
    dummy: B,
    mel: B,
    cols: B,
    h1: B,
    x: B,
    xn: B,
    q: B,
    k: B,
    v: B,
    wv: B,
    mlp: B,
    scores: B,
    enc_pos: B,
    dec_pos: B,
    feat: B,
    kcross: B,
    vcross: B,
    kself: B,
    vself: B,
    toks: B,
    dx: B,
    dn: B,
    dq: B,
    dwv: B,
    dmlp: B,
    logits: B,
    scratch: B,
    suppress: B,
    /// Whether `suppress` holds the list yet.
    suppress_set: bool,
    /// Keeps the card awake while someone speaks; made on first use.
    awake: Option<super::awake::Awake>,
    /// Whether to keep it awake while someone speaks: separate graphics cards only.
    use_awake: bool,
    chosen: B,
    /// Audio positions in the last encoding.
    frames_out: usize,
}

/// The graphics card to use: the fastest one, or for testing the first whose name contains
/// PANORAM_GPU (WGPU_BACKEND chooses Vulkan, DX12, Metal or GL).
/// Every kernel here writes its workgroup memory before reading it (reviewed Dec 19, 2026:
/// mm, attend, flash, best, mv, layer_norm, softmax), so wgpu's zero-filling of it before each
/// workgroup is wasted work. A new kernel must keep to that, or set this back to true for it.
fn compile_options<'a>(constants: &'a [(&'a str, f64)]) -> wgpu::PipelineCompilationOptions<'a> {
    let zero = std::env::var_os("PANORAM_SPEECH_ZERO_FILL").is_some();
    wgpu::PipelineCompilationOptions { constants, zero_initialize_workgroup_memory: zero }
}

/// Held while listing graphics cards. Some drivers lock up when two threads list or open cards at
/// once (seen with device.rs's list during the engine's start), so every list takes this first.
pub(crate) static CARDS: std::sync::Mutex<()> = std::sync::Mutex::new(());

pub(crate) fn pick_adapter(instance: &wgpu::Instance) -> Result<wgpu::Adapter> {
    let _cards = CARDS.lock().unwrap_or_else(|e| e.into_inner());
    if let Ok(want) = std::env::var("PANORAM_GPU") {
        let all = pollster::block_on(instance.enumerate_adapters(wgpu::Backends::all()));
        let names: Vec<String> = all.iter().map(|a| format!("{} ({:?})", a.get_info().name, a.get_info().backend)).collect();
        return all
            .into_iter()
            .find(|a| format!("{} ({:?})", a.get_info().name, a.get_info().backend).to_lowercase().contains(&want.to_lowercase()))
            .ok_or_else(|| anyhow!("no graphics card matching {want:?} among {names:?}"));
    }
    // The fastest kind of card first, and Vulkan or Metal before OpenGL. Not DirectX 12: its
    // built-in shader compiler (FXC) takes minutes for these kernels at every start (238 s
    // measured on an RTX 2080 SUPER, against 3 ms on Vulkan), so without Vulkan the processor
    // is quicker. Nearly every Windows card has Vulkan.
    let rank = |i: &wgpu::AdapterInfo| {
        let kind = match i.device_type {
            wgpu::DeviceType::DiscreteGpu => 0,
            wgpu::DeviceType::IntegratedGpu => 1,
            wgpu::DeviceType::VirtualGpu => 2,
            wgpu::DeviceType::Other => 3,
            wgpu::DeviceType::Cpu => 4,
        };
        let api = match i.backend {
            wgpu::Backend::Vulkan | wgpu::Backend::Metal => 0,
            _ => 1,
        };
        (kind, api)
    };
    let all = pollster::block_on(instance.enumerate_adapters(wgpu::Backends::all()));
    let names: Vec<String> = all.iter().map(|a| format!("{} ({:?})", a.get_info().name, a.get_info().backend)).collect();
    all.into_iter()
        .filter(|a| a.get_info().backend != wgpu::Backend::Dx12)
        .min_by_key(|a| rank(&a.get_info()))
        .ok_or_else(|| anyhow!("no graphics card with Vulkan, Metal or OpenGL among {names:?}"))
}

/// Gathers the weights while reading the model: half-precision matrices (one buffer each, in
/// order) and the small 32-bit numbers (biases and layer-norm scales) in one list.
struct Loader<'a> {
    t: &'a Tensors,
    small: Vec<f32>,
    weights: Vec<(String, Vec<u16>)>,
}

impl Loader<'_> {
    fn put(&mut self, v: Vec<f32>) -> u32 {
        let at = self.small.len() as u32;
        self.small.extend(v);
        at
    }

    fn lin(&mut self, name: &str, has_bias: bool) -> Result<Lin> {
        let (shape, h) = self.t.get(&format!("{name}.weight"))?;
        let outs = shape[0];
        let ins: usize = shape[1..].iter().product();
        let h = h.clone();
        let bias = if has_bias { Some(self.put(self.t.f32(&format!("{name}.bias"))?)) } else { None };
        self.weights.push((name.to_string(), h));
        Ok(Lin { w: self.weights.len() - 1, bias, outs: outs as u32, ins: ins as u32 })
    }

    fn ln(&mut self, name: &str) -> Result<u32> {
        let mut v = self.t.f32(&format!("{name}.weight"))?;
        v.extend(self.t.f32(&format!("{name}.bias"))?);
        Ok(self.put(v))
    }

    fn attn(&mut self, pre: &str) -> Result<Attn> {
        Ok(Attn {
            q: self.lin(&format!("{pre}.q_proj"), true)?,
            k: self.lin(&format!("{pre}.k_proj"), false)?,
            v: self.lin(&format!("{pre}.v_proj"), true)?,
            o: self.lin(&format!("{pre}.out_proj"), true)?,
        })
    }

    fn blocks(&mut self, side: &str, n: usize, cross: bool) -> Result<Vec<Block>> {
        let mut out = vec![];
        for i in 0..n {
            let pre = format!("model.{side}.layers.{i}");
            let ln1 = self.ln(&format!("{pre}.self_attn_layer_norm"))?;
            let attn = self.attn(&format!("{pre}.self_attn"))?;
            let cross = if cross {
                let l = self.ln(&format!("{pre}.encoder_attn_layer_norm"))?;
                Some((l, self.attn(&format!("{pre}.encoder_attn"))?))
            } else {
                None
            };
            let ln2 = self.ln(&format!("{pre}.final_layer_norm"))?;
            let fc1 = self.lin(&format!("{pre}.fc1"), true)?;
            let fc2 = self.lin(&format!("{pre}.fc2"), true)?;
            out.push(Block { ln1, attn, cross, ln2, fc1, fc2 });
        }
        Ok(out)
    }
}

/// A 32-bit number as a half, only if the half is exactly the same number.
pub fn to_half(x: f32) -> Option<u16> {
    let b = x.to_bits();
    let sign = ((b >> 16) & 0x8000) as u16;
    let exp = ((b >> 23) & 0xff) as i32;
    let mant = b & 0x7f_ffff;
    if exp == 0 {
        return (mant == 0).then_some(sign);
    }
    if exp == 255 {
        return (mant == 0).then_some(sign | 0x7c00);
    }
    let e = exp - 127;
    if e > 15 {
        return None;
    }
    if e >= -14 {
        return (mant & 0x1fff == 0).then_some(sign | (((e + 15) as u16) << 10) | (mant >> 13) as u16);
    }
    let full = 0x80_0000 | mant;
    let s = (-(e + 1)) as u32;
    if s > 23 || full & ((1 << s) - 1) != 0 {
        return None;
    }
    Some(sign | (full >> s) as u16)
}

pub fn from_half(h: u16) -> f32 {
    let sign = ((h & 0x8000) as u32) << 16;
    let exp = ((h >> 10) & 0x1f) as u32;
    let mant = (h & 0x3ff) as u32;
    let bits = match exp {
        0 if mant == 0 => sign,
        0 => {
            // Subnormal: mant * 2^-24.
            let v = mant as f32 / 16_777_216.0;
            return if sign != 0 { -v } else { v };
        }
        31 => sign | 0x7f80_0000 | (mant << 13),
        _ => sign | ((exp + 112) << 23) | (mant << 13),
    };
    f32::from_bits(bits)
}

/// The tensors of a safetensors file, as halves (32-bit tensors are narrowed, and refused if any
/// value would change; matrices stored as whole numbers, quant.rs, are turned back into halves).
#[derive(Default)]
pub struct Tensors {
    map: HashMap<String, (Vec<usize>, Vec<u16>)>,
}

impl Tensors {
    pub fn read(path: &Path) -> Result<Tensors> {
        let bytes = std::fs::read(path).with_context(|| format!("read {}", path.display()))?;
        Tensors::parse(&bytes)
    }

    pub fn parse(bytes: &[u8]) -> Result<Tensors> {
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
            let halves: Vec<u16> = match t["dtype"].as_str() {
                Some("F16") => raw.chunks_exact(2).map(|c| u16::from_le_bytes([c[0], c[1]])).collect(),
                Some("F32") => raw
                    .chunks_exact(4)
                    .map(|c| {
                        let x = f32::from_le_bytes([c[0], c[1], c[2], c[3]]);
                        to_half(x).ok_or_else(|| anyhow!("{name}: {x} isn't exactly a half"))
                    })
                    .collect::<Result<_>>()?,
                Some("U8") if quant.is_some() => {
                    packed.push((name.clone(), shape, raw.to_vec()));
                    continue;
                }
                other => bail!("{name}: unsupported type {other:?}"),
            };
            map.insert(name.clone(), (shape, halves));
        }
        // Stored matrices: their numbers with their scales (and lowest values) back to halves.
        if let Some(s) = quant {
            let mut jobs = vec![];
            for (name, shape, raw) in packed {
                let (rows, row_bytes) = (shape[0], shape.get(1).copied().unwrap_or(0));
                let cols = row_bytes * 8 / s.bits as usize;
                let scales = map.remove(&format!("{name}.scale")).ok_or_else(|| anyhow!("{name}: no scales"))?.1;
                let lows = match s.offset {
                    true => Some(map.remove(&format!("{name}.low")).ok_or_else(|| anyhow!("{name}: no lowest values"))?.1),
                    false => None,
                };
                jobs.push((name, rows, cols, raw, scales, lows));
            }
            // Each matrix on its own thread: loading takes about as long as the half-precision file.
            use rayon::prelude::*;
            let done: Vec<(String, (Vec<usize>, Vec<u16>))> = jobs
                .into_par_iter()
                .map(|(name, rows, cols, raw, scales, lows)| {
                    let halves = super::quant::expand(&s, &raw, &scales, lows.as_deref(), rows * cols)?;
                    Ok((name, (vec![rows, cols], halves)))
                })
                .collect::<Result<_>>()?;
            map.extend(done);
        }
        Ok(Tensors { map })
    }

    /// Every tensor: its name, shape and halves.
    pub fn iter(&self) -> impl Iterator<Item = (&String, &(Vec<usize>, Vec<u16>))> {
        self.map.iter()
    }

    /// The same tensors with `prefix` before each name.
    pub fn prefixed(self, prefix: &str) -> Tensors {
        Tensors { map: self.map.into_iter().map(|(k, v)| (format!("{prefix}{k}"), v)).collect() }
    }

    pub fn insert(&mut self, name: String, shape: Vec<usize>, halves: Vec<u16>) {
        self.map.insert(name, (shape, halves));
    }

    pub fn get(&self, name: &str) -> Result<&(Vec<usize>, Vec<u16>)> {
        self.map.get(name).ok_or_else(|| anyhow!("the speech model has no {name}"))
    }

    pub fn f32(&self, name: &str) -> Result<Vec<f32>> {
        Ok(self.get(name)?.1.iter().map(|&h| from_half(h)).collect())
    }

    /// Writes the tensors as a half-precision safetensors file.
    pub fn write(&self, path: &Path) -> Result<()> {
        let mut names: Vec<&String> = self.map.keys().collect();
        names.sort();
        let mut header = serde_json::Map::new();
        let mut at = 0usize;
        for name in &names {
            let (shape, h) = &self.map[*name];
            header.insert(
                (*name).clone(),
                serde_json::json!({"dtype": "F16", "shape": shape, "data_offsets": [at, at + h.len() * 2]}),
            );
            at += h.len() * 2;
        }
        let mut head = serde_json::to_vec(&serde_json::Value::Object(header))?;
        while head.len() % 8 != 0 {
            head.push(b' ');
        }
        let mut out = Vec::with_capacity(8 + head.len() + at);
        out.extend_from_slice(&(head.len() as u64).to_le_bytes());
        out.extend_from_slice(&head);
        for name in &names {
            for h in &self.map[*name].1 {
                out.extend_from_slice(&h.to_le_bytes());
            }
        }
        let tmp = path.with_extension("part");
        std::fs::write(&tmp, &out)?;
        std::fs::rename(&tmp, path)?;
        Ok(())
    }
}

/// The positions the audio encoder adds: Whisper's sinusoids, computed the way candle computes them.
pub(crate) fn sinusoids(length: usize, channels: usize) -> Vec<f32> {
    let half = channels / 2;
    let inc = 10000f32.ln() / (half - 1) as f32;
    let inv: Vec<f32> = (0..half).map(|i| (i as f32 * (-inc)).exp()).collect();
    let mut out = vec![0f32; length * channels];
    for t in 0..length {
        for i in 0..half {
            let s = t as f32 * inv[i];
            out[t * channels + i] = s.sin();
            out[t * channels + half + i] = s.cos();
        }
    }
    out
}

fn halves_to_words(h: &[u16]) -> Vec<u8> {
    let mut out: Vec<u8> = h.iter().flat_map(|x| x.to_le_bytes()).collect();
    while out.len() % 4 != 0 {
        out.extend_from_slice(&[0, 0]);
    }
    out
}

fn floats(v: &[f32]) -> Vec<u8> {
    v.iter().flat_map(|x| x.to_le_bytes()).collect()
}

/// What identifies a check's verdict: this build's kernels and the card and driver they ran on.
fn check_key(info: &wgpu::AdapterInfo) -> String {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    SHADERS.hash(&mut h);
    format!(
        "{} {:016x} {} {:?} {:x}:{:x} {} {}",
        env!("CARGO_PKG_VERSION"),
        h.finish(),
        info.name,
        info.backend,
        info.vendor,
        info.device,
        info.driver,
        info.driver_info
    )
    .replace(['\t', '\n'], " ")
}

fn check_file() -> std::path::PathBuf {
    // Tests may read a real models folder (config::TEST_DOWNLOADS) but write only their own.
    let dir = if cfg!(test) { crate::config::app_dir() } else { crate::config::models_dir() };
    dir.join("speech-checks.txt")
}

fn checked(key: &str) -> Option<String> {
    let text = std::fs::read_to_string(check_file()).ok()?;
    text.lines().filter_map(|l| l.split_once('\t')).find(|(k, _)| *k == key).map(|(_, v)| v.to_string())
}

fn remember(key: &str, verdict: &str) {
    let path = check_file();
    let old = std::fs::read_to_string(&path).unwrap_or_default();
    // Keep the newest few: one line per card and driver this computer has had.
    let mut lines: Vec<&str> = old.lines().filter(|l| l.split_once('\t').map(|(k, _)| k != key).unwrap_or(false)).collect();
    let line = format!("{key}\t{}", verdict.replace(['\t', '\n'], " "));
    lines.push(&line);
    let keep = &lines[lines.len().saturating_sub(16)..];
    let _ = std::fs::create_dir_all(path.parent().unwrap_or(Path::new(".")));
    let _ = std::fs::write(&path, keep.join("\n") + "\n");
}

/// How a model's own check of the card runs: given the engine with its weights uploaded, it compares
/// the card with the processor and returns how long each took (card ms, processor ms).
type Check<'a> = Box<dyn FnOnce(&mut Speech, &Tensors) -> Result<(f64, f64)> + 'a>;

impl Speech {
    pub fn new(t: &Tensors, shape: Shape) -> Result<Speech> {
        // candle's tanh approximation by default: it gives exactly today's transcripts. The exact
        // GELU (what Whisper was trained with) measured no better on the test clips (Dec 2026).
        let gelu = match std::env::var("PANORAM_SPEECH_GELU").as_deref() {
            Ok("erf") => GELU_ERF,
            _ => GELU_TANH,
        };
        Self::open(t, shape, "", gelu, Box::new(|s: &mut Speech, t: &Tensors| s.self_check(t)))
    }

    /// Whisper's encoder alone, with the exact (erf) GELU, for a model built on it (turn_end.rs):
    /// weights named as Whisper's (`model.encoder.…`), `shape.dec_layers` 0. `name` keeps its
    /// remembered verdict apart from speech's. `check` compares the card's encoder with the
    /// processor's on the same input (bailing with "differ" when they don't match) and returns
    /// (card ms, processor ms); the processor is used when it's faster.
    pub fn encoder_only(
        t: &Tensors,
        shape: Shape,
        name: &str,
        check: impl FnOnce(&mut Speech) -> Result<(f64, f64)>,
    ) -> Result<Speech> {
        if shape.dec_layers != 0 {
            bail!("an encoder alone has no decoder layers");
        }
        let check: Check = Box::new(move |s: &mut Speech, _: &Tensors| {
            s.check_halves()?;
            let times = check(s)?;
            s.tune_big()?;
            Ok(times)
        });
        Self::open(t, shape, &format!("{name} "), GELU_ERF, check)
    }

    fn open(t: &Tensors, shape: Shape, name: &str, gelu: u32, check: Check) -> Result<Speech> {
        let instance = wgpu::Instance::new(wgpu::InstanceDescriptor::new_without_display_handle_from_env());
        let adapter = pick_adapter(&instance)?;
        let info = adapter.get_info();
        if info.device_type == wgpu::DeviceType::Cpu && std::env::var_os("PANORAM_ALLOW_SOFTWARE_GPU").is_none() {
            bail!("only a software graphics device ({})", info.name);
        }
        // A card already checked with this driver and this build: reuse its verdict.
        let key = format!("{name}{}", check_key(&info));
        let checking = std::env::var_os("PANORAM_SPEECH_NO_CHECK").is_none();
        // For tests: use this card even when the processor is faster, without remembering it.
        let keep_card = std::env::var_os("PANORAM_SPEECH_KEEP_CARD").is_some();
        let known = if checking && !keep_card { checked(&key) } else { None };
        if let Some(v) = known.as_deref().filter(|v| !v.starts_with("card")) {
            bail!("checked before: {v}");
        }
        let (device, queue) = pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
            label: Some("panoram-speech"),
            required_limits: adapter.limits(),
            // For timing each call (PANORAM_SPEECH_PROFILE=2), where the card offers it.
            required_features: adapter.features() & wgpu::Features::TIMESTAMP_QUERY,
            ..Default::default()
        }))?;
        // The card running out of memory is noted, and speech moves to the processor (whisper.rs
        // `Engine`): it ran out twice on Dec 26, 2026 and went on on the card.
        let out_of_memory = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let oom = out_of_memory.clone();
        device.on_uncaptured_error(std::sync::Arc::new(move |e: wgpu::Error| {
            if matches!(e, wgpu::Error::OutOfMemory { .. }) {
                oom.store(true, std::sync::atomic::Ordering::Relaxed);
            }
            crate::logs::append("speech", &format!("graphics card: {e}"))
        }));
        let scope = device.push_error_scope(wgpu::ErrorFilter::Validation);
        let memory = device.push_error_scope(wgpu::ErrorFilter::OutOfMemory);
        let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("panoram-speech"),
            source: wgpu::ShaderSource::Wgsl(SHADERS.into()),
        });
        let storage = |binding: u32, read_only: bool| wgpu::BindGroupLayoutEntry {
            binding,
            visibility: wgpu::ShaderStages::COMPUTE,
            ty: wgpu::BindingType::Buffer {
                ty: wgpu::BufferBindingType::Storage { read_only },
                has_dynamic_offset: false,
                min_binding_size: None,
            },
            count: None,
        };
        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("speech"),
            entries: &[
                storage(0, true),
                storage(1, true),
                storage(2, true),
                storage(3, true),
                storage(4, false),
                wgpu::BindGroupLayoutEntry {
                    binding: 5,
                    visibility: wgpu::ShaderStages::COMPUTE,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: true,
                        min_binding_size: wgpu::BufferSize::new(96),
                    },
                    count: None,
                },
            ],
        });
        let pl = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("speech"),
            bind_group_layouts: &[Some(&layout)],
            immediate_size: 0,
        });
        let t0 = std::time::Instant::now();
        let pipelines: Vec<wgpu::ComputePipeline> = ENTRIES
            .iter()
            .map(|e| {
                let t1 = std::time::Instant::now();
                let p = device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
                    label: Some(e),
                    layout: Some(&pl),
                    module: &module,
                    entry_point: Some(e),
                    compilation_options: compile_options(&[]),
                    cache: None,
                });
                if std::env::var_os("PANORAM_SPEECH_PROFILE").is_some() {
                    eprintln!("{e}: {:.0} ms", t1.elapsed().as_secs_f64() * 1000.0);
                }
                p
            })
            .collect();
        crate::logs::append("speech", &format!("{} ({:?}): kernels prepared in {:.0} ms", info.name, info.backend, t0.elapsed().as_secs_f64() * 1000.0));
        let params = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("speech-params"),
            size: PARAM_STRIDE * MAX_CALLS as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let staging = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("speech-out"),
            size: (2 * shape.vocab.max(1) * 4) as u64,
            usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let mut s = Speech {
            device,
            queue,
            adapter: format!("{} ({:?})", info.name, info.backend),
            pipelines,
            module,
            pipeline_layout: pl,
            mv_lanes: 8,
            mv_entry: MV,
            big_rows: std::env::var("PANORAM_SPEECH_BIG").ok().and_then(|v| v.parse().ok()).unwrap_or(u32::MAX),
            layout,
            params,
            bufs: vec![],
            groups: HashMap::new(),
            staging,
            shape: shape.clone(),
            gelu,
            small: 0,
            conv1: Lin { w: 0, bias: None, outs: 0, ins: 0 },
            conv2: Lin { w: 0, bias: None, outs: 0, ins: 0 },
            enc: vec![],
            enc_ln: 0,
            dec: vec![],
            dec_ln: 0,
            tokens_table: 0,
            dummy: 0,
            mel: 0,
            cols: 0,
            h1: 0,
            x: 0,
            xn: 0,
            q: 0,
            k: 0,
            v: 0,
            wv: 0,
            mlp: 0,
            scores: 0,
            enc_pos: 0,
            dec_pos: 0,
            feat: 0,
            kcross: 0,
            vcross: 0,
            kself: 0,
            vself: 0,
            toks: 0,
            dx: 0,
            dn: 0,
            dq: 0,
            dwv: 0,
            dmlp: 0,
            logits: 0,
            scratch: 0,
            suppress: 0,
            suppress_set: false,
            awake: None,
            use_awake: info.device_type == wgpu::DeviceType::DiscreteGpu,
            chosen: 0,
            frames_out: 0,
            out_of_memory,
        };
        // A remembered verdict's choices: "card mv=<threads> big=<rows>".
        let setting = |name: &str| -> Option<u32> {
            known.as_deref()?.split_whitespace().find_map(|w| w.strip_prefix(name)?.strip_prefix('=')?.parse().ok())
        };
        if let Some(lanes) = setting("mv") {
            s.use_mv(lanes);
        }
        if let Some(rows) = setting("big") {
            s.big_rows = rows;
        }
        s.upload(t)?;
        if let Some(e) = pollster::block_on(memory.pop()) {
            bail!("graphics card: {e}");
        }
        if let Some(e) = pollster::block_on(scope.pop()) {
            bail!("graphics card: {e}");
        }
        if checking && known.is_none() {
            let t0 = std::time::Instant::now();
            let verdict = match check(&mut s, t) {
                Ok((card, cpu)) if card > cpu && !keep_card => {
                    format!("the processor is faster here ({cpu:.0} ms against {card:.0} ms)")
                }
                Ok((card, cpu)) => {
                    crate::logs::append("speech", &format!("{}: card {card:.0} ms, processor {cpu:.0} ms", s.adapter));
                    format!("card mv={} big={}", s.mv_lanes, s.big_rows)
                }
                // Only a wrong result is remembered: other errors may not happen next time.
                Err(e) if format!("{e}").contains("differ") || format!("{e}").contains("read as") || format!("{e}").contains("picked") => {
                    format!("{e}")
                }
                Err(e) => return Err(e),
            };
            if !keep_card {
                remember(&key, &verdict);
            }
            crate::logs::append("speech", &format!("{}: checked against the processor in {:.0} ms: {verdict}", s.adapter, t0.elapsed().as_secs_f64() * 1000.0));
            if !verdict.starts_with("card") {
                bail!("{verdict}");
            }
        }
        Ok(s)
    }

    fn buffer(&mut self, label: &str, floats_len: usize) -> B {
        let b = self.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some(label),
            size: (floats_len.max(4) * 4) as u64,
            usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::COPY_SRC,
            mapped_at_creation: false,
        });
        self.bufs.push(b);
        self.bufs.len() - 1
    }

    fn buffer_with(&mut self, label: &str, bytes: &[u8]) -> B {
        let b = self.device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some(label),
            contents: bytes,
            usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::COPY_SRC,
        });
        self.bufs.push(b);
        self.bufs.len() - 1
    }

    fn upload(&mut self, t: &Tensors) -> Result<()> {
        let sh = self.shape.clone();
        let w = sh.width;
        if !self.bufs.is_empty() {
            bail!("weights must be the first buffers");
        }
        let mut ld = Loader { t, small: vec![], weights: vec![] };
        let conv1 = ld.lin("model.encoder.conv1", true)?;
        let conv2 = ld.lin("model.encoder.conv2", true)?;
        let enc = ld.blocks("encoder", sh.enc_layers, false)?;
        let enc_ln = ld.ln("model.encoder.layer_norm")?;
        let dec = ld.blocks("decoder", sh.dec_layers, true)?;
        // An encoder alone (encoder_only) has no decoder: placeholders keep the buffers' places.
        let decoder = sh.dec_layers > 0;
        let dec_ln = if decoder { ld.ln("model.decoder.layer_norm")? } else { 0 };
        let table = if decoder { t.get("model.decoder.embed_tokens.weight")?.1.clone() } else { vec![0; 2] };
        let dec_pos = if decoder { t.f32("model.decoder.embed_positions.weight")? } else { vec![0.0] };
        let Loader { small, weights, .. } = ld;

        // Weights go up first, in order, so a Lin's index is its buffer's.
        for (name, h) in &weights {
            self.buffer_with(name, &halves_to_words(h));
        }
        self.conv1 = conv1;
        self.conv2 = conv2;
        self.enc = enc;
        self.enc_ln = enc_ln;
        self.dec = dec;
        self.dec_ln = dec_ln;
        self.small = self.buffer_with("small", &floats(&small));
        self.tokens_table = self.buffer_with("tokens", &halves_to_words(&table));
        self.dec_pos = self.buffer_with("dec-pos", &floats(&dec_pos));
        self.enc_pos = self.buffer_with("enc-pos", &floats(&sinusoids(sh.audio_ctx, w)));
        self.dummy = self.buffer("dummy", 4);

        let frames = sh.audio_ctx * 2;
        let s = sh.audio_ctx;
        let l = sh.text_ctx;
        self.mel = self.buffer("mel", sh.n_mels * frames);
        self.cols = self.buffer("cols", (frames * sh.n_mels * 3).max(s * w * 3));
        self.h1 = self.buffer("h1", frames * w);
        self.x = self.buffer("x", s * w);
        self.xn = self.buffer("xn", s * w);
        self.q = self.buffer("q", s * w);
        self.k = self.buffer("k", s * w);
        self.v = self.buffer("v", s * w);
        self.wv = self.buffer("wv", s * w);
        self.mlp = self.buffer("mlp", s * w * 4);
        self.scores = self.buffer("scores", sh.heads * s * s.max(l));
        self.feat = self.buffer("feat", s * w);
        self.kcross = self.buffer("kcross", sh.dec_layers * s * w);
        self.vcross = self.buffer("vcross", sh.dec_layers * s * w);
        self.kself = self.buffer("kself", sh.dec_layers * l * w);
        self.vself = self.buffer("vself", sh.dec_layers * l * w);
        self.toks = self.buffer("toks", l);
        self.dx = self.buffer("dx", l * w);
        self.dn = self.buffer("dn", l * w);
        self.dq = self.buffer("dq", l * w);
        self.dwv = self.buffer("dwv", l * w);
        self.dmlp = self.buffer("dmlp", l * w * 4);
        self.logits = self.buffer("logits", 2 * sh.vocab);
        self.scratch = self.buffer("scratch", SCRATCH);
        self.suppress = self.buffer("suppress", sh.vocab);
        self.chosen = self.buffer("chosen", 4);
        Ok(())
    }

    /// Y[m rows] (+)= X · W^T (+ bias), rows of X `x_row` apart starting at `x_off`.
    fn linear(&self, calls: &mut Vec<Call>, l: Lin, x: B, x_off: usize, rows: usize, out: B, out_off: usize, flags: u32) {
        let w = l.ins as usize;
        let mut f = flags;
        if l.bias.is_some() {
            f |= BIAS;
        }
        calls.push(Call {
            entry: MM,
            binds: [x, l.w, self.dummy, self.small, out],
            p: P {
                m: rows as u32,
                n: l.outs,
                k: l.ins,
                batch: 1,
                a_off: x_off as u32,
                a_ms: w as u32,
                a_ks: 1,
                b_ks: 1,
                b_ns: l.ins,
                c_off: out_off as u32,
                c_ms: l.outs,
                c_ns: 1,
                bias_off: l.bias.unwrap_or(0),
                flags: f,
                bh: 1,
                scale: 1.0,
                ..Default::default()
            },
            groups: (l.outs.div_ceil(64), (rows as u32).div_ceil(64), 1),
        });
        if rows <= MV_ROWS && l.ins % 2 == 0 && std::env::var_os("PANORAM_SPEECH_NO_MV").is_none() {
            let c = calls.last_mut().unwrap();
            c.entry = self.mv_entry;
            c.groups = (l.outs.div_ceil(256 / self.mv_lanes), 1, 1);
            return;
        }
        // Too few workgroups to keep the card busy: split the sums and add them up after.
        let groups = l.outs.div_ceil(64) * (rows as u32).div_ceil(64);
        let mut splits = ENOUGH_GROUPS.div_ceil(groups).min(MAX_SPLITS).min(l.ins / 64).max(1);
        while splits > 1 && splits as usize * rows * l.outs as usize > SCRATCH {
            splits -= 1;
        }
        if splits > 1 && std::env::var_os("PANORAM_SPEECH_NO_SPLIT").is_none() {
            let mut c = calls.pop().unwrap();
            let finish = Call {
                entry: MM_SUM,
                binds: [self.scratch, self.dummy, self.dummy, self.small, out],
                p: P { splits, ..c.p },
                groups: Self::spread(rows * l.outs as usize),
            };
            c.binds[4] = self.scratch;
            c.p.splits = splits;
            c.groups.2 = splits;
            calls.push(c);
            calls.push(finish);
        }
    }

    fn layer_norm(&self, calls: &mut Vec<Call>, at: u32, x: B, out: B, rows: usize) {
        calls.push(Call {
            entry: LN,
            binds: [x, self.dummy, self.dummy, self.small, out],
            p: P { n: self.shape.width as u32, bias_off: at, eps: 1e-5, ..Default::default() },
            groups: (rows as u32, 1, 1),
        });
    }

    /// Attention of `rows` queries (in `q`) over `keys` keys and values starting at `kv_off` in
    /// `kb`/`vb`, written to `wv`. With `causal`, query r sees keys up to `first + r`.
    #[allow(clippy::too_many_arguments)]
    fn attention(&self, calls: &mut Vec<Call>, q: B, rows: usize, kb: B, vb: B, kv_off: usize, keys: usize, wv: B, causal: Option<usize>) {
        let h = self.shape.heads as u32;
        let w = self.shape.width as u32;
        let d = w / h;
        let (rows32, keys32) = (rows as u32, keys as u32);
        // Few queries (the decoder): one workgroup per query and head does it all.
        if rows <= 4 && keys <= ATTEND_KEYS && d <= 64 && d % 4 == 0 && std::env::var_os("PANORAM_SPEECH_NO_ATTEND").is_none() {
            let splits = if std::env::var_os("PANORAM_SPEECH_NO_SPLIT").is_some() {
                1
            } else {
                (ENOUGH_GROUPS.div_ceil(rows32 * h)).min(keys32 / 64).max(1)
            };
            let p = P {
                m: rows32,
                n: keys32,
                k: d,
                batch: h,
                a_ms: w,
                b_off: kv_off as u32,
                b_ns: w,
                c_ms: w,
                flags: if causal.is_some() { CAUSAL } else { 0 },
                extra: causal.unwrap_or(0) as u32,
                scale: 1.0 / (d as f32).sqrt(),
                splits,
                ..Default::default()
            };
            if splits > 1 {
                calls.push(Call { entry: ATTEND, binds: [q, self.dummy, kb, vb, self.scratch], p, groups: (rows32, h, splits) });
                calls.push(Call { entry: ATTEND_SUM, binds: [self.scratch, self.dummy, self.dummy, self.dummy, wv], p, groups: (rows32, h, 1) });
            } else {
                calls.push(Call { entry: ATTEND, binds: [q, self.dummy, kb, vb, wv], p, groups: (rows32, h, 1) });
            }
            return;
        }
        // Many queries over keys in the same layout (the encoder): no score table at all.
        if d == 64 && rows > 64 && causal.is_none() && kv_off == 0 && std::env::var_os("PANORAM_SPEECH_NO_FLASH").is_none() {
            let splits: u32 = match std::env::var("PANORAM_SPEECH_FLASH_SPLITS") {
                // Splitting the keys measured no faster (Dec 2026): the threads, not the card's
                // groups, are the limit.
                Ok(v) => v.parse().unwrap_or(1),
                Err(_) => 1,
            };
            let splits = splits.clamp(1, keys32.div_ceil(32));
            let p = P { m: rows32, n: keys32, k: d, batch: h, a_ms: w, c_ms: w, scale: 1.0 / (d as f32).sqrt(), splits, ..Default::default() };
            if splits > 1 && (rows32 * h * splits * (d + 2)) as usize <= SCRATCH {
                calls.push(Call { entry: FLASH, binds: [q, self.dummy, kb, vb, self.scratch], p, groups: (rows32.div_ceil(64), h, splits) });
                calls.push(Call { entry: ATTEND_SUM, binds: [self.scratch, self.dummy, self.dummy, self.dummy, wv], p, groups: (rows32, h, 1) });
            } else {
                let p = P { splits: 1, ..p };
                calls.push(Call { entry: FLASH, binds: [q, self.dummy, kb, vb, wv], p, groups: (rows32.div_ceil(64), h, 1) });
            }
            return;
        }
        calls.push(Call {
            entry: MM,
            binds: [q, self.dummy, kb, self.dummy, self.scores],
            p: P {
                m: rows32,
                n: keys32,
                k: d,
                batch: h,
                a_bs: d,
                a_ms: w,
                a_ks: 1,
                b_off: kv_off as u32,
                b_bs: d,
                b_ks: 1,
                b_ns: w,
                c_bs: rows32 * keys32,
                c_ms: keys32,
                c_ns: 1,
                scale: 1.0 / (d as f32).sqrt(),
                ..Default::default()
            },
            groups: (keys32.div_ceil(64), rows32.div_ceil(64), h),
        });
        let total = rows32 * h;
        calls.push(Call {
            entry: SOFTMAX,
            binds: [self.dummy, self.dummy, self.dummy, self.dummy, self.scores],
            p: P {
                m: rows32,
                n: keys32,
                batch: h,
                flags: if causal.is_some() { CAUSAL } else { 0 },
                extra: causal.unwrap_or(0) as u32,
                ..Default::default()
            },
            groups: (total.min(65535), total.div_ceil(65535), 1),
        });
        calls.push(Call {
            entry: MM,
            binds: [self.scores, self.dummy, vb, self.dummy, wv],
            p: P {
                m: rows32,
                n: d,
                k: keys32,
                batch: h,
                a_bs: rows32 * keys32,
                a_ms: keys32,
                a_ks: 1,
                b_off: kv_off as u32,
                b_bs: d,
                b_ks: w,
                b_ns: 1,
                c_bs: d,
                c_ms: w,
                c_ns: 1,
                scale: 1.0,
                ..Default::default()
            },
            groups: (d.div_ceil(64), rows32.div_ceil(64), h),
        });
    }

    fn spread(n: usize) -> (u32, u32, u32) {
        let g = n.div_ceil(64) as u32;
        if g <= 65535 {
            (g, 1, 1)
        } else {
            (65535, g.div_ceil(65535), 1)
        }
    }

    /// mm_big in place of mm for the products big enough for it on this card.
    fn retile(&self, calls: &[Call]) -> Vec<Call> {
        let mut out = calls.to_vec();
        for c in &mut out {
            if c.entry == MM && c.p.splits <= 1 && c.p.m >= self.big_rows {
                c.entry = MM_BIG;
                c.groups = (c.p.n.div_ceil(128), c.p.m.div_ceil(128), c.groups.2);
            }
        }
        out
    }

    fn run(&mut self, calls: &[Call], before: impl FnOnce(&mut wgpu::CommandEncoder, &[wgpu::Buffer])) -> Result<()> {
        let calls = &self.retile(calls)[..];
        if calls.len() > MAX_CALLS {
            bail!("too many calls ({})", calls.len());
        }
        let mut bytes = vec![0u8; calls.len() * PARAM_STRIDE as usize];
        for (i, c) in calls.iter().enumerate() {
            bytes[i * PARAM_STRIDE as usize..i * PARAM_STRIDE as usize + 96].copy_from_slice(&c.p.bytes());
        }
        self.queue.write_buffer(&self.params, 0, &bytes);
        for c in calls {
            if !self.groups.contains_key(&c.binds) {
                let e = |i: u32, b: B| wgpu::BindGroupEntry { binding: i, resource: self.bufs[b].as_entire_binding() };
                let g = self.device.create_bind_group(&wgpu::BindGroupDescriptor {
                    label: None,
                    layout: &self.layout,
                    entries: &[
                        e(0, c.binds[0]),
                        e(1, c.binds[1]),
                        e(2, c.binds[2]),
                        e(3, c.binds[3]),
                        e(4, c.binds[4]),
                        wgpu::BindGroupEntry {
                            binding: 5,
                            resource: wgpu::BindingResource::Buffer(wgpu::BufferBinding {
                                buffer: &self.params,
                                offset: 0,
                                size: wgpu::BufferSize::new(96),
                            }),
                        },
                    ],
                });
                self.groups.insert(c.binds, g);
            }
        }
        let mut enc = self.device.create_command_encoder(&Default::default());
        before(&mut enc, &self.bufs);
        if std::env::var("PANORAM_SPEECH_PROFILE").as_deref() == Ok("2") && self.device.features().contains(wgpu::Features::TIMESTAMP_QUERY) {
            return self.profile(enc, calls);
        }
        {
            let mut pass = enc.begin_compute_pass(&Default::default());
            for (i, c) in calls.iter().enumerate() {
                pass.set_pipeline(&self.pipelines[c.entry]);
                pass.set_bind_group(0, &self.groups[&c.binds], &[(i as u64 * PARAM_STRIDE) as u32]);
                pass.dispatch_workgroups(c.groups.0, c.groups.1, c.groups.2);
            }
        }
        self.queue.submit([enc.finish()]);
        Ok(())
    }

    /// Every finite half, read as weights by both product kernels (times the identity), must come
    /// back exactly.
    fn check_halves(&mut self) -> Result<()> {
        let all: Vec<u16> = (0..=u16::MAX).filter(|h| (h >> 10) & 0x1f != 0x1f).collect();
        let n = all.len() / 2;
        let w = self.buffer_with("check-halves", &halves_to_words(&all[..n * 2]));
        let l = Lin { w, bias: None, outs: n as u32, ins: 2 };
        for rows in [2usize, 8] {
            let mut x = vec![0f32; rows * 2];
            x[0] = 1.0;
            x[3] = 1.0;
            let xb = self.buffer_with("check-x", &floats(&x));
            let mut calls = vec![];
            self.linear(&mut calls, l, xb, 0, rows, self.scratch, 0, 0);
            self.run(&calls, |_, _| {})?;
            let got = self.read(self.scratch, rows * n)?;
            for j in 0..2 {
                for i in 0..n {
                    let want = from_half(all[i * 2 + j]);
                    if got[j * n + i] != want {
                        bail!("half {:#06x} read as {} (should be {want})", all[i * 2 + j], got[j * n + i]);
                    }
                }
            }
        }
        Ok(())
    }

    /// Runs a short piece of audio and two decoder steps on this card and on the processor, and
    /// refuses the card if they disagree, so a card or driver that computes something wrong falls
    /// back to the processor instead of mishearing. The sizes reach every kernel and every way of
    /// splitting the work that real speech uses.
    /// Times one encoder layer's first product at the 30-second size (1,500 rows) with mm and
    /// mm_big, and uses mm_big for big products when it gives the same numbers faster.
    fn tune_big(&mut self) -> Result<()> {
        if std::env::var_os("PANORAM_SPEECH_BIG").is_some() {
            return Ok(());
        }
        let rows = self.shape.audio_ctx;
        let fc1 = self.enc[0].fc1;
        let ms = |t: std::time::Instant| t.elapsed().as_secs_f64() * 1000.0;
        let time = |s: &mut Speech, big: u32| -> Result<(f64, Vec<f32>)> {
            s.big_rows = big;
            let mut best = f64::MAX;
            for _ in 0..3 {
                let mut calls = vec![];
                s.linear(&mut calls, fc1, s.x, 0, rows, s.mlp, 0, 0);
                let t0 = std::time::Instant::now();
                s.run(&calls, |_, _| {})?;
                s.read(s.mlp, 1)?;
                best = best.min(ms(t0));
            }
            Ok((best, s.read(s.mlp, rows * fc1.outs as usize)?))
        };
        let (plain, a) = time(self, u32::MAX)?;
        let (big, b) = time(self, 512)?;
        let scale = a.iter().fold(0f32, |m, x| m.max(x.abs())).max(1e-6);
        let same = super::max_diff(&a, &b) / scale <= 1e-5;
        self.big_rows = if same && big < plain { 512 } else { u32::MAX };
        crate::logs::append("speech", &format!("{}: big products {plain:.2} ms, with big tiles {big:.2} ms{}", self.adapter, if same { "" } else { " (differs: not used)" }));
        Ok(())
    }

    /// Uses `mv` with this many threads an output, making its pipeline the first time.
    fn use_mv(&mut self, lanes: u32) {
        if lanes == self.mv_lanes || !MV_CHOICES.contains(&lanes) {
            return;
        }
        let constants = [("MV_LANES", lanes as f64)];
        self.pipelines.push(self.device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
            label: Some("mv"),
            layout: Some(&self.pipeline_layout),
            module: &self.module,
            entry_point: Some("mv"),
            compilation_options: compile_options(&constants),
            cache: None,
        }));
        self.mv_lanes = lanes;
        self.mv_entry = self.pipelines.len() - 1;
    }

    /// Returns how long the card and the processor take for a short command (an encode and 15
    /// decoder steps), in milliseconds.
    fn self_check(&mut self, t: &Tensors) -> Result<(f64, f64)> {
        use super::{max_diff, sample};
        let sh = self.shape.clone();
        self.check_halves()?;
        let mut cpu = super::speech_cpu::SpeechCpu::new(t, sh.clone(), self.gelu == GELU_TANH)?;
        let close = |what: &str, a: &[f32], b: &[f32]| -> Result<()> {
            let scale = b.iter().fold(0f32, |m, x| m.max(x.abs())).max(1e-6);
            let d = max_diff(a, b) / scale;
            if a.len() != b.len() || !(d <= 1e-3) {
                bail!("{what} differs from the processor's by {d:.2e} of its largest value");
            }
            Ok(())
        };
        let frames = 300;
        let mel = sample(sh.n_mels * frames, 7, -1.0, 1.5);
        let ms = |t: std::time::Instant| t.elapsed().as_secs_f64() * 1000.0;
        self.encode(&mel, frames, frames)?;
        let t0 = std::time::Instant::now();
        cpu.encode(&mel, frames, frames)?;
        let cpu_encode = ms(t0);
        close("the encoder's output", &self.features()?, &cpu.features())?;
        let mut tokens: Vec<u32> = [50257u32, 50362, 1820, 345, 2134, 11, 290, 13].iter().map(|&x| x.min(sh.vocab as u32 - 1)).collect();
        let a = self.step(&tokens, 0, 2)?;
        let b = cpu.step(&tokens, 0, 2)?;
        close("the first scores", &a.concat(), &b.concat())?;
        let top = |v: &[f32]| v.iter().enumerate().max_by(|x, y| x.1.total_cmp(y.1)).map(|(i, _)| i as u32).unwrap_or(0);
        tokens.push(top(&b[1]));
        let from = tokens.len() - 1;
        let a = self.step(&tokens, from, 1)?;
        let t0 = std::time::Instant::now();
        let b = cpu.step(&tokens, from, 1)?;
        let cpu_step = ms(t0);
        close("the next scores", &a[0], &b[0])?;
        let none = vec![0f32; sh.vocab];
        let picked = self.next(&tokens, from, &none)? as usize;
        self.suppress_set = false;
        let best = b[0].iter().copied().fold(f32::NEG_INFINITY, f32::max);
        let scale = b[0].iter().fold(0f32, |m, x| m.max(x.abs()));
        if picked >= sh.vocab || b[0][picked] < best - 1e-3 * scale {
            bail!("the card picked token {picked}, not the highest score");
        }
        // The card's times, now that it is warm (the same work again).
        // Best of three, so one-off costs (first use of a size, the driver waking up) don't count.
        let mut card_encode = f64::MAX;
        for _ in 0..3 {
            let t0 = std::time::Instant::now();
            self.encode(&mel, frames, frames)?;
            self.features()?;
            card_encode = card_encode.min(ms(t0));
        }
        // The decoder's steps with each number of threads per output; keep the fastest that
        // gives the processor's scores.
        let mut best = (f64::MAX, self.mv_lanes);
        for lanes in MV_CHOICES {
            self.use_mv(lanes);
            let a = self.step(&tokens, from, 1)?;
            if close("", &a[0], &b[0]).is_err() {
                continue;
            }
            let mut step = f64::MAX;
            for _ in 0..3 {
                let t0 = std::time::Instant::now();
                self.next(&tokens, from, &none)?;
                step = step.min(ms(t0));
            }
            crate::logs::append("speech", &format!("{}: mv with {lanes} threads an output: step {step:.2} ms", self.adapter));
            if step < best.0 {
                best = (step, lanes);
            }
        }
        if best.0 == f64::MAX {
            bail!("the decoder's steps differ from the processor's with every kernel shape");
        }
        self.use_mv(best.1);
        let card_step = best.0;
        self.tune_big()?;
        self.suppress_set = false;
        crate::logs::append(
            "speech",
            &format!("{}: encode {card_encode:.1} ms, step {card_step:.2} ms; processor {cpu_encode:.1} ms, {cpu_step:.2} ms", self.adapter),
        );
        Ok((card_encode + 15.0 * card_step, cpu_encode + 15.0 * cpu_step))
    }

    /// Runs the calls one pass each with the card's clock, and prints the slowest.
    fn profile(&self, mut enc: wgpu::CommandEncoder, calls: &[Call]) -> Result<()> {
        let n = calls.len() as u32;
        let set = self.device.create_query_set(&wgpu::QuerySetDescriptor { label: None, ty: wgpu::QueryType::Timestamp, count: n * 2 });
        let size = n as u64 * 16;
        let resolve = self.device.create_buffer(&wgpu::BufferDescriptor { label: None, size, usage: wgpu::BufferUsages::QUERY_RESOLVE | wgpu::BufferUsages::COPY_SRC, mapped_at_creation: false });
        let back = self.device.create_buffer(&wgpu::BufferDescriptor { label: None, size, usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST, mapped_at_creation: false });
        for (i, c) in calls.iter().enumerate() {
            let mut pass = enc.begin_compute_pass(&wgpu::ComputePassDescriptor {
                label: None,
                timestamp_writes: Some(wgpu::ComputePassTimestampWrites {
                    query_set: &set,
                    beginning_of_pass_write_index: Some(i as u32 * 2),
                    end_of_pass_write_index: Some(i as u32 * 2 + 1),
                }),
            });
            pass.set_pipeline(&self.pipelines[c.entry]);
            pass.set_bind_group(0, &self.groups[&c.binds], &[(i as u64 * PARAM_STRIDE) as u32]);
            pass.dispatch_workgroups(c.groups.0, c.groups.1, c.groups.2);
        }
        enc.resolve_query_set(&set, 0..n * 2, &resolve, 0);
        enc.copy_buffer_to_buffer(&resolve, 0, &back, 0, size);
        self.queue.submit([enc.finish()]);
        let slice = back.slice(..);
        let (tx, rx) = std::sync::mpsc::channel();
        slice.map_async(wgpu::MapMode::Read, move |r| {
            let _ = tx.send(r);
        });
        self.device.poll(wgpu::PollType::wait_indefinitely()).map_err(|e| anyhow!("graphics card: {e}"))?;
        rx.recv()?.map_err(|e| anyhow!("{e}"))?;
        let view = slice.get_mapped_range().map_err(|e| anyhow!("{e:?}"))?;
        let stamps: Vec<u64> = view.chunks_exact(8).map(|c| u64::from_le_bytes(c.try_into().unwrap())).collect();
        drop(view);
        back.unmap();
        let period = self.queue.get_timestamp_period() as f64 / 1e6;
        let mut by: HashMap<String, (f64, usize)> = HashMap::new();
        let mut total = 0.0;
        for (i, c) in calls.iter().enumerate() {
            let ms = stamps[i * 2 + 1].saturating_sub(stamps[i * 2]) as f64 * period;
            total += ms;
            let key = format!("{} m{} n{} k{} b{}", ENTRIES.get(c.entry).unwrap_or(&"mv"), c.p.m, c.p.n, c.p.k, c.p.batch);
            let e = by.entry(key).or_default();
            e.0 += ms;
            e.1 += 1;
        }
        let mut v: Vec<_> = by.into_iter().collect();
        v.sort_by(|a, b| b.1 .0.total_cmp(&a.1 .0));
        eprintln!("card time {total:.3} ms over {n} calls");
        for (k, (ms, count)) in v.iter().take(8) {
            eprintln!("  {ms:.3} ms  {count}x {k}");
        }
        Ok(())
    }

    /// The card ran out of memory since this was set up.
    pub fn out_of_memory(&self) -> bool {
        self.out_of_memory.load(std::sync::atomic::Ordering::Relaxed)
    }

    /// Encodes `frames` columns of a log-mel spectrogram (rows of `stride` numbers, one row per
    /// mel band), and prepares every decoder layer's keys and values for it.
    pub fn encode(&mut self, mel: &[f32], stride: usize, frames: usize) -> Result<()> {
        let sh = self.shape.clone();
        let w = sh.width;
        if frames > sh.audio_ctx * 2 || frames < 2 {
            bail!("{frames} audio frames");
        }
        if let Some(a) = &self.awake {
            a.rest();
        }
        let mut packed = Vec::with_capacity(sh.n_mels * frames);
        for b in 0..sh.n_mels {
            packed.extend_from_slice(&mel[b * stride..b * stride + frames]);
        }
        self.queue.write_buffer(&self.bufs[self.mel], 0, &floats(&packed));
        let s = (frames - 1) / 2 + 1;
        let mut calls = vec![];
        // First convolution: columns of the mel bands, then the product.
        calls.push(Call {
            entry: COLUMNS,
            binds: [self.mel, self.dummy, self.dummy, self.dummy, self.cols],
            p: P { m: frames as u32, n: sh.n_mels as u32, k: 1, batch: frames as u32, a_ms: frames as u32, a_ks: 1, ..Default::default() },
            groups: Self::spread(frames * sh.n_mels * 3),
        });
        self.linear(&mut calls, self.conv1, self.cols, 0, frames, self.h1, 0, self.gelu);
        calls.push(Call {
            entry: COLUMNS,
            binds: [self.h1, self.dummy, self.dummy, self.dummy, self.cols],
            p: P { m: s as u32, n: w as u32, k: 2, batch: frames as u32, a_ms: 1, a_ks: w as u32, ..Default::default() },
            groups: Self::spread(s * w * 3),
        });
        // x already holds the positions (copied below), so the convolution adds onto them.
        self.linear(&mut calls, self.conv2, self.cols, 0, s, self.x, 0, self.gelu | ACCUMULATE);
        for b in &self.enc {
            self.layer_norm(&mut calls, b.ln1, self.x, self.xn, s);
            self.linear(&mut calls, b.attn.q, self.xn, 0, s, self.q, 0, 0);
            self.linear(&mut calls, b.attn.k, self.xn, 0, s, self.k, 0, 0);
            self.linear(&mut calls, b.attn.v, self.xn, 0, s, self.v, 0, 0);
            self.attention(&mut calls, self.q, s, self.k, self.v, 0, s, self.wv, None);
            self.linear(&mut calls, b.attn.o, self.wv, 0, s, self.x, 0, ACCUMULATE);
            self.layer_norm(&mut calls, b.ln2, self.x, self.xn, s);
            self.linear(&mut calls, b.fc1, self.xn, 0, s, self.mlp, 0, self.gelu);
            self.linear(&mut calls, b.fc2, self.mlp, 0, s, self.x, 0, ACCUMULATE);
        }
        self.layer_norm(&mut calls, self.enc_ln, self.x, self.feat, s);
        for (i, b) in self.dec.iter().enumerate() {
            let (_, a) = b.cross.as_ref().unwrap();
            self.linear(&mut calls, a.k, self.feat, 0, s, self.kcross, i * s * w, 0);
            self.linear(&mut calls, a.v, self.feat, 0, s, self.vcross, i * s * w, 0);
        }
        let (pos, x) = (self.enc_pos, self.x);
        let t0 = std::time::Instant::now();
        self.run(&calls, |enc, bufs| enc.copy_buffer_to_buffer(&bufs[pos], 0, &bufs[x], 0, (s * w * 4) as u64))?;
        if std::env::var_os("PANORAM_SPEECH_PROFILE").is_some() {
            let _ = self.device.poll(wgpu::PollType::wait_indefinitely());
            eprintln!("encode {frames} frames: {:.2} ms ({} calls)", t0.elapsed().as_secs_f64() * 1000.0, calls.len());
        }
        self.frames_out = s;
        Ok(())
    }

    /// The decoder's calls over `tokens[from..]`, ending with the scores of the last `rows`
    /// positions in `logits`.
    fn decoder_calls(&mut self, tokens: &[u32], from: usize, rows: usize) -> Result<Vec<Call>> {
        let sh = self.shape.clone();
        let w = sh.width;
        let l = sh.text_ctx;
        let s = self.frames_out;
        let m = tokens.len() - from;
        if tokens.len() > l || m == 0 || rows == 0 || rows > m.min(2) {
            bail!("decoder step of {m} tokens at {from}");
        }
        let t: Vec<f32> = tokens[from..].iter().map(|&x| x as f32).collect();
        self.queue.write_buffer(&self.bufs[self.toks], 0, &floats(&t));
        let mut calls = vec![];
        calls.push(Call {
            entry: EMBED,
            binds: [self.toks, self.tokens_table, self.dummy, self.dec_pos, self.dx],
            p: P { m: m as u32, n: w as u32, extra: from as u32, ..Default::default() },
            groups: Self::spread(m * w),
        });
        let keys = from + m;
        for (i, b) in self.dec.iter().enumerate() {
            let base = i * l * w;
            self.layer_norm(&mut calls, b.ln1, self.dx, self.dn, m);
            self.linear(&mut calls, b.attn.q, self.dn, 0, m, self.dq, 0, 0);
            self.linear(&mut calls, b.attn.k, self.dn, 0, m, self.kself, base + from * w, 0);
            self.linear(&mut calls, b.attn.v, self.dn, 0, m, self.vself, base + from * w, 0);
            self.attention(&mut calls, self.dq, m, self.kself, self.vself, base, keys, self.dwv, Some(from));
            self.linear(&mut calls, b.attn.o, self.dwv, 0, m, self.dx, 0, ACCUMULATE);
            let (cl, ca) = b.cross.as_ref().unwrap();
            self.layer_norm(&mut calls, *cl, self.dx, self.dn, m);
            self.linear(&mut calls, ca.q, self.dn, 0, m, self.dq, 0, 0);
            self.attention(&mut calls, self.dq, m, self.kcross, self.vcross, i * s * w, s, self.dwv, None);
            self.linear(&mut calls, ca.o, self.dwv, 0, m, self.dx, 0, ACCUMULATE);
            self.layer_norm(&mut calls, b.ln2, self.dx, self.dn, m);
            self.linear(&mut calls, b.fc1, self.dn, 0, m, self.dmlp, 0, self.gelu);
            self.linear(&mut calls, b.fc2, self.dmlp, 0, m, self.dx, 0, ACCUMULATE);
        }
        self.layer_norm(&mut calls, self.dec_ln, self.dx, self.dn, m);
        let table = Lin { w: self.tokens_table, bias: None, outs: sh.vocab as u32, ins: w as u32 };
        self.linear(&mut calls, table, self.dn, (m - rows) * w, rows, self.logits, 0, 0);
        Ok(calls)
    }

    /// Copies `floats` numbers from buffer `b` back from the card.
    fn read(&self, b: B, floats: usize) -> Result<Vec<f32>> {
        let size = (floats * 4) as u64;
        // The staging buffer holds two rows of scores; anything larger (checks) gets its own.
        let big;
        let staging = if size <= self.staging.size() {
            &self.staging
        } else {
            big = self.device.create_buffer(&wgpu::BufferDescriptor {
                label: None,
                size,
                usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            });
            &big
        };
        let mut enc = self.device.create_command_encoder(&Default::default());
        enc.copy_buffer_to_buffer(&self.bufs[b], 0, staging, 0, size);
        self.queue.submit([enc.finish()]);
        let slice = staging.slice(..size);
        let (tx, rx) = std::sync::mpsc::channel();
        slice.map_async(wgpu::MapMode::Read, move |r| {
            let _ = tx.send(r);
        });
        self.device.poll(wgpu::PollType::wait_indefinitely()).map_err(|e| anyhow!("graphics card: {e}"))?;
        rx.recv()?.map_err(|e| anyhow!("reading back from the graphics card: {e}"))?;
        let out = {
            let data = slice.get_mapped_range().map_err(|e| anyhow!("reading back from the graphics card: {e:?}"))?;
            data.chunks_exact(4).map(|c| f32::from_le_bytes([c[0], c[1], c[2], c[3]])).collect()
        };
        staging.unmap();
        Ok(out)
    }

    /// Runs the decoder over `tokens[from..]` (the earlier ones are remembered) and returns the
    /// scores of the last `rows` positions (1 or 2), each `vocab` long.
    pub fn step(&mut self, tokens: &[u32], from: usize, rows: usize) -> Result<Vec<Vec<f32>>> {
        let calls = self.decoder_calls(tokens, from, rows)?;
        let t0 = std::time::Instant::now();
        self.run(&calls, |_, _| {})?;
        let v = self.shape.vocab;
        let all = self.read(self.logits, rows * v)?;
        if std::env::var_os("PANORAM_SPEECH_PROFILE").is_some() {
            eprintln!("step {} at {from}: {:.2} ms", tokens.len() - from, t0.elapsed().as_secs_f64() * 1000.0);
        }
        Ok(all.chunks(v).map(|c| c.to_vec()).collect())
    }

    /// Like [`Speech::step`] for one new token, but picks the next token on the card (highest
    /// score after `suppress`, 0 or minus infinity per token) and reads back only that.
    pub fn next(&mut self, tokens: &[u32], from: usize, suppress: &[f32]) -> Result<u32> {
        if !self.suppress_set {
            self.queue.write_buffer(&self.bufs[self.suppress], 0, &floats(suppress));
            self.suppress_set = true;
        }
        let mut calls = self.decoder_calls(tokens, from, 1)?;
        calls.push(Call {
            entry: BEST,
            binds: [self.logits, self.dummy, self.dummy, self.suppress, self.chosen],
            p: P { n: self.shape.vocab as u32, ..Default::default() },
            groups: (1, 1, 1),
        });
        let t0 = std::time::Instant::now();
        self.run(&calls, |_, _| {})?;
        let got = self.read(self.chosen, 1)?[0] as u32;
        if std::env::var_os("PANORAM_SPEECH_PROFILE").is_some() {
            eprintln!("next at {from}: {:.2} ms", t0.elapsed().as_secs_f64() * 1000.0);
        }
        Ok(got)
    }

    /// A handle that keeps this card awake while someone speaks ([`super::awake::Awake`]); separate
    /// graphics cards only. They lower their clock when idle: an RTX 2080 SUPER took 49 ms a clip
    /// after 300 ms of quiet and 19–20 ms kept awake (17.5 back to back). Built-in graphics share
    /// the processor's power and memory: AMD's integrated Radeon took 190 ms either way and 198 kept
    /// awake (its pulses, sized to 5 ms, took 18 ms), and usually transcribes on the processor anyway.
    /// The startup check can't measure this: it has kept the card busy for seconds, and the clock
    /// stays up for seconds after (13–15 ms "after quiet" even after 2 s). PANORAM_SPEECH_AWAKE=0/1
    /// overrides.
    pub fn awake(&mut self) -> Option<super::awake::Awake> {
        let forced = std::env::var("PANORAM_SPEECH_AWAKE").ok().map(|v| v == "1");
        if !forced.unwrap_or(self.use_awake) {
            return None;
        }
        let (d, q) = (&self.device, &self.queue);
        Some(self.awake.get_or_insert_with(|| super::awake::Awake::new(d, q)).clone())
    }

    /// The encoder's output for the last encoding ([positions][width]), for comparisons.
    pub fn features(&mut self) -> Result<Vec<f32>> {
        let n = self.frames_out * self.shape.width;
        let tmp = self.device.create_buffer(&wgpu::BufferDescriptor {
            label: None,
            size: (n * 4) as u64,
            usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let mut enc = self.device.create_command_encoder(&Default::default());
        enc.copy_buffer_to_buffer(&self.bufs[self.feat], 0, &tmp, 0, (n * 4) as u64);
        self.queue.submit([enc.finish()]);
        let slice = tmp.slice(..);
        let (tx, rx) = std::sync::mpsc::channel();
        slice.map_async(wgpu::MapMode::Read, move |r| {
            let _ = tx.send(r);
        });
        self.device.poll(wgpu::PollType::wait_indefinitely()).map_err(|e| anyhow!("graphics card: {e}"))?;
        rx.recv()?.map_err(|e| anyhow!("reading back from the graphics card: {e}"))?;
        let data = slice.get_mapped_range().map_err(|e| anyhow!("reading back from the graphics card: {e:?}"))?;
        Ok(data.chunks_exact(4).map(|c| f32::from_le_bytes([c[0], c[1], c[2], c[3]])).collect())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn halves_round_trip_exactly() {
        for h in 0..=u16::MAX {
            let x = from_half(h);
            if x.is_nan() {
                continue;
            }
            assert_eq!(to_half(x), Some(h), "half {h:#06x} = {x}");
        }
        // Values that aren't halves are refused, not rounded.
        assert_eq!(to_half(0.1), None);
        assert_eq!(to_half(1e-8), None);
        assert_eq!(to_half(70000.0), None);
    }
}

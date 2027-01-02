//! The router model's text layers on the processor: Gated DeltaNet (linear attention) and gated full
//! attention, read from one GGUF file that [`super`]'s packer writes. The large matrices are
//! k-quant tensors multiplied by candle's quantized matmul; the recurrence, attention and norms are
//! plain f32 loops. Only the rows of the token table a step needs are read: the embeddings of the
//! tokens fed, and the output scores of the candidate tokens asked for.
//!
//! The arithmetic: zero-centred RMSNorm (x * (1 + w))
//! around each block and on the attention heads, the gated RMSNorm after the recurrence (x * w *
//! silu(z)), the causal convolution of width 4 with SiLU, the recurrent gated delta rule with
//! L2-normalised queries and keys, rotary positions on the first quarter of each attention head
//! (all three of its position ids are equal for text, which is plain rotary), and tied embeddings.

use anyhow::{anyhow, bail, Context, Result};
use candle_core::quantized::{gguf_file, QMatMul, QTensor};
use candle_core::{Device, Module, Tensor};
use std::sync::Arc;

/// The text model's sizes, from the file's metadata.
#[derive(Clone, Debug)]
pub struct Config {
    pub hidden: usize,
    pub intermediate: usize,
    pub heads: usize,
    pub kv_heads: usize,
    pub head_dim: usize,
    pub lin_k_heads: usize,
    pub lin_v_heads: usize,
    pub lin_k_dim: usize,
    pub lin_v_dim: usize,
    pub conv: usize,
    pub eps: f32,
    pub rope_theta: f32,
    pub rotary_dim: usize,
    /// One per layer: true for full attention, false for linear attention.
    pub full: Vec<bool>,
    pub vocab: usize,
}

/// Metadata keys, shared with the packer.
pub(crate) const KEY_TOKENIZER: &str = "tokenizer.json";
pub(crate) const KEY_VERSION: &str = "projord.model";
pub(crate) const KEY_LAYERS: &str = "router.layer_types";

impl Config {
    pub(crate) fn numbers(&self) -> Vec<(&'static str, f64)> {
        vec![
            ("router.hidden_size", self.hidden as f64),
            ("router.intermediate_size", self.intermediate as f64),
            ("router.num_attention_heads", self.heads as f64),
            ("router.num_key_value_heads", self.kv_heads as f64),
            ("router.head_dim", self.head_dim as f64),
            ("router.linear_num_key_heads", self.lin_k_heads as f64),
            ("router.linear_num_value_heads", self.lin_v_heads as f64),
            ("router.linear_key_head_dim", self.lin_k_dim as f64),
            ("router.linear_value_head_dim", self.lin_v_dim as f64),
            ("router.linear_conv_kernel_dim", self.conv as f64),
            ("router.rms_norm_eps", self.eps as f64),
            ("router.rope_theta", self.rope_theta as f64),
            ("router.rotary_dim", self.rotary_dim as f64),
            ("router.vocab_size", self.vocab as f64),
        ]
    }

    /// From a Hugging Face config.json (its `text_config`, or the top level).
    pub(crate) fn from_hf(v: &serde_json::Value) -> Result<Config> {
        let t = v.get("text_config").unwrap_or(v);
        let u = |k: &str| t[k].as_u64().map(|x| x as usize).ok_or_else(|| anyhow!("config.json has no {k}"));
        let rope = t.get("rope_parameters").unwrap_or(t);
        let theta = rope["rope_theta"].as_f64().or_else(|| t["rope_theta"].as_f64()).unwrap_or(1e7) as f32;
        let partial = rope["partial_rotary_factor"].as_f64().or_else(|| t["partial_rotary_factor"].as_f64()).unwrap_or(0.25);
        let head_dim = u("head_dim")?;
        let full = t["layer_types"]
            .as_array()
            .ok_or_else(|| anyhow!("config.json has no layer_types"))?
            .iter()
            .map(|x| x.as_str() == Some("full_attention"))
            .collect();
        Ok(Config {
            hidden: u("hidden_size")?,
            intermediate: u("intermediate_size")?,
            heads: u("num_attention_heads")?,
            kv_heads: u("num_key_value_heads")?,
            head_dim,
            lin_k_heads: u("linear_num_key_heads")?,
            lin_v_heads: u("linear_num_value_heads")?,
            lin_k_dim: u("linear_key_head_dim")?,
            lin_v_dim: u("linear_value_head_dim")?,
            conv: u("linear_conv_kernel_dim")?,
            eps: t["rms_norm_eps"].as_f64().unwrap_or(1e-6) as f32,
            rope_theta: theta,
            rotary_dim: (head_dim as f64 * partial) as usize,
            full,
            vocab: u("vocab_size")?,
        })
    }

    fn from_gguf(c: &gguf_file::Content) -> Result<Config> {
        let n = |k: &str| -> Result<f64> {
            match c.metadata.get(k) {
                Some(gguf_file::Value::F64(x)) => Ok(*x),
                Some(gguf_file::Value::F32(x)) => Ok(*x as f64),
                Some(gguf_file::Value::U32(x)) => Ok(*x as f64),
                Some(gguf_file::Value::U64(x)) => Ok(*x as f64),
                _ => bail!("the model file has no {k}"),
            }
        };
        let u = |k: &str| n(k).map(|x| x as usize);
        let layers = match c.metadata.get(KEY_LAYERS) {
            Some(gguf_file::Value::String(s)) => s.chars().map(|ch| ch == 'f').collect(),
            _ => bail!("the model file has no {KEY_LAYERS}"),
        };
        Ok(Config {
            hidden: u("router.hidden_size")?,
            intermediate: u("router.intermediate_size")?,
            heads: u("router.num_attention_heads")?,
            kv_heads: u("router.num_key_value_heads")?,
            head_dim: u("router.head_dim")?,
            lin_k_heads: u("router.linear_num_key_heads")?,
            lin_v_heads: u("router.linear_num_value_heads")?,
            lin_k_dim: u("router.linear_key_head_dim")?,
            lin_v_dim: u("router.linear_value_head_dim")?,
            conv: u("router.linear_conv_kernel_dim")?,
            eps: n("router.rms_norm_eps")? as f32,
            rope_theta: n("router.rope_theta")? as f32,
            rotary_dim: u("router.rotary_dim")?,
            full: layers,
            vocab: u("router.vocab_size")?,
        })
    }

    fn lin_k(&self) -> usize {
        self.lin_k_heads * self.lin_k_dim
    }
    fn lin_v(&self) -> usize {
        self.lin_v_heads * self.lin_v_dim
    }
    fn conv_dim(&self) -> usize {
        2 * self.lin_k() + self.lin_v()
    }
}

struct Linear {
    qkv: QMatMul,
    z: QMatMul,
    b: QMatMul,
    a: QMatMul,
    /// (channels, width), oldest input first.
    conv: Vec<f32>,
    dt_bias: Vec<f32>,
    /// -exp(A_log)
    neg_a: Vec<f32>,
    norm: Vec<f32>,
    out: QMatMul,
}

struct Full {
    q: QMatMul,
    k: QMatMul,
    v: QMatMul,
    o: QMatMul,
    q_norm: Vec<f32>,
    k_norm: Vec<f32>,
}

enum Mixer {
    Linear(Linear),
    Full(Full),
}

struct Layer {
    input_norm: Vec<f32>,
    post_norm: Vec<f32>,
    mixer: Mixer,
    gate: QMatMul,
    up: QMatMul,
    down: QMatMul,
}

/// What a layer remembers of the tokens fed so far.
#[derive(Clone)]
enum Memory {
    /// The last `conv - 1` inputs of the convolution (oldest first), and each head's state
    /// (key dim x value dim).
    Linear { conv: Vec<f32>, state: Vec<f32> },
    /// Keys and values of every position, `kv_heads * head_dim` each.
    Full { keys: Vec<f32>, values: Vec<f32> },
}

/// Everything the model remembers after some tokens: clone it to try several continuations.
#[derive(Clone)]
pub struct State {
    pub(crate) pos: usize,
    memory: Vec<Memory>,
    /// The final normed hidden state of the last token fed.
    last: Vec<f32>,
    /// The tokens fed, in order.
    pub(crate) ids: Vec<u32>,
}

pub struct Model {
    pub cfg: Config,
    layers: Vec<Layer>,
    embed: Arc<QTensor>,
    norm: Vec<f32>,
    inv_freq: Vec<f32>,
    pub tokenizer: tokenizers::Tokenizer,
    pub version: String,
}

fn vec_of(t: &QTensor) -> Result<Vec<f32>> {
    Ok(t.dequantize(&Device::Cpu)?.flatten_all()?.to_vec1::<f32>()?)
}

/// x * (1 + w) / rms(x), in place, per row of `w.len()`.
fn rms_norm1p(x: &mut [f32], w: &[f32], eps: f32) {
    for row in x.chunks_mut(w.len()) {
        let ms = row.iter().map(|v| v * v).sum::<f32>() / row.len() as f32;
        let r = 1.0 / (ms + eps).sqrt();
        for (v, wi) in row.iter_mut().zip(w) {
            *v = *v * r * (1.0 + wi);
        }
    }
}

fn silu(x: f32) -> f32 {
    x / (1.0 + (-x).exp())
}

fn sigmoid(x: f32) -> f32 {
    1.0 / (1.0 + (-x).exp())
}

fn softplus(x: f32) -> f32 {
    if x > 20.0 {
        x
    } else {
        x.exp().ln_1p()
    }
}

fn l2norm(x: &mut [f32]) {
    let r = 1.0 / (x.iter().map(|v| v * v).sum::<f32>() + 1e-6).sqrt();
    x.iter_mut().for_each(|v| *v *= r);
}

/// A model file to read tensors from: on disk, or opened into memory.
trait ReadSeek: std::io::Read + std::io::Seek {}

impl<T: std::io::Read + std::io::Seek> ReadSeek for T {}

fn mm(w: &QMatMul, x: &Tensor) -> Result<Vec<f32>> {
    Ok(w.forward(x)?.flatten_all()?.to_vec1::<f32>()?)
}

impl Model {
    /// Reads a model file written by the packer.
    pub fn load(path: &std::path::Path) -> Result<Model> {
        // A version from Projord is locked on disk (own_models.rs): opened into memory first.
        let mut f: Box<dyn ReadSeek> = if crate::own_models::is_locked(path) {
            Box::new(std::io::Cursor::new(crate::own_models::read(path)?))
        } else {
            Box::new(std::io::BufReader::new(std::fs::File::open(path).with_context(|| format!("opening {}", path.display()))?))
        };
        let c = gguf_file::Content::read(&mut f).map_err(|e| anyhow!("reading {}: {e}", path.display()))?;
        let cfg = Config::from_gguf(&c)?;
        let text = |k: &str| match c.metadata.get(k) {
            Some(gguf_file::Value::String(s)) => Ok(s.clone()),
            _ => Err(anyhow!("the model file has no {k}")),
        };
        let tokenizer = tokenizers::Tokenizer::from_bytes(text(KEY_TOKENIZER)?.as_bytes()).map_err(|e| anyhow!("tokenizer: {e}"))?;
        let version = text(KEY_VERSION).unwrap_or_default();
        let dev = Device::Cpu;
        let f = std::cell::RefCell::new(f);
        let get = |name: &str| -> Result<QTensor> { c.tensor(&mut *f.borrow_mut(), name, &dev).map_err(|e| anyhow!("{name}: {e}")) };
        let mut layers = Vec::with_capacity(cfg.full.len());
        for (i, &full) in cfg.full.iter().enumerate() {
            let p = format!("layers.{i}.");
            let qm = |n: &str| -> Result<QMatMul> { Ok(QMatMul::from_qtensor(get(&format!("{p}{n}"))?)?) };
            let mixer = if full {
                Mixer::Full(Full {
                    q: qm("self_attn.q_proj.weight")?,
                    k: qm("self_attn.k_proj.weight")?,
                    v: qm("self_attn.v_proj.weight")?,
                    o: qm("self_attn.o_proj.weight")?,
                    q_norm: vec_of(&get(&format!("{p}self_attn.q_norm.weight"))?)?,
                    k_norm: vec_of(&get(&format!("{p}self_attn.k_norm.weight"))?)?,
                })
            } else {
                let a_log = vec_of(&get(&format!("{p}linear_attn.A_log"))?)?;
                Mixer::Linear(Linear {
                    qkv: qm("linear_attn.in_proj_qkv.weight")?,
                    z: qm("linear_attn.in_proj_z.weight")?,
                    b: qm("linear_attn.in_proj_b.weight")?,
                    a: qm("linear_attn.in_proj_a.weight")?,
                    conv: vec_of(&get(&format!("{p}linear_attn.conv1d.weight"))?)?,
                    dt_bias: vec_of(&get(&format!("{p}linear_attn.dt_bias"))?)?,
                    neg_a: a_log.iter().map(|x| -x.exp()).collect(),
                    norm: vec_of(&get(&format!("{p}linear_attn.norm.weight"))?)?,
                    out: qm("linear_attn.out_proj.weight")?,
                })
            };
            layers.push(Layer {
                input_norm: vec_of(&get(&format!("{p}input_layernorm.weight"))?)?,
                post_norm: vec_of(&get(&format!("{p}post_attention_layernorm.weight"))?)?,
                mixer,
                gate: qm("mlp.gate_proj.weight")?,
                up: qm("mlp.up_proj.weight")?,
                down: qm("mlp.down_proj.weight")?,
            });
        }
        let embed = Arc::new(get("embed_tokens.weight")?);
        let norm = vec_of(&get("norm.weight")?)?;
        let half = cfg.rotary_dim / 2;
        let inv_freq = (0..half).map(|i| 1.0 / cfg.rope_theta.powf((2 * i) as f32 / cfg.rotary_dim as f32)).collect();
        Ok(Model { cfg, layers, embed, norm, inv_freq, tokenizer, version })
    }

    /// Nothing fed yet.
    pub fn new_state(&self) -> State {
        let c = &self.cfg;
        let memory = c
            .full
            .iter()
            .map(|&full| {
                if full {
                    Memory::Full { keys: vec![], values: vec![] }
                } else {
                    Memory::Linear {
                        conv: vec![0.0; (c.conv - 1) * c.conv_dim()],
                        state: vec![0.0; c.lin_v_heads * c.lin_k_dim * c.lin_v_dim],
                    }
                }
            })
            .collect();
        State { pos: 0, memory, last: vec![], ids: vec![] }
    }

    pub fn encode(&self, text: &str) -> Result<Vec<u32>> {
        Ok(self.tokenizer.encode(text, false).map_err(|e| anyhow!("tokenizer: {e}"))?.get_ids().to_vec())
    }

    pub fn decode(&self, ids: &[u32]) -> String {
        self.tokenizer.decode(ids, false).unwrap_or_default()
    }

    pub fn token(&self, text: &str) -> Option<u32> {
        self.tokenizer.token_to_id(text)
    }

    /// The token table's rows for `ids`, as f32.
    fn rows(&self, ids: &[u32]) -> Result<Vec<f32>> {
        let t = Tensor::new(ids, &Device::Cpu)?;
        Ok(self.embed.embedding(&t)?.flatten_all()?.to_vec1::<f32>()?)
    }

    /// Feeds `ids` after what `st` already holds.
    pub fn feed(&self, st: &mut State, ids: &[u32]) -> Result<()> {
        if ids.is_empty() {
            return Ok(());
        }
        let c = &self.cfg;
        let (n, h) = (ids.len(), c.hidden);
        let mut x = self.rows(ids)?;
        for (layer, mem) in self.layers.iter().zip(st.memory.iter_mut()) {
            let mut hs = x.clone();
            rms_norm1p(&mut hs, &layer.input_norm, c.eps);
            let ht = Tensor::from_vec(hs, (n, h), &Device::Cpu)?;
            let out = match (&layer.mixer, mem) {
                (Mixer::Linear(l), Memory::Linear { conv, state }) => self.linear(l, &ht, n, conv, state)?,
                (Mixer::Full(a), Memory::Full { keys, values }) => self.attention(a, &ht, n, st.pos, keys, values)?,
                _ => bail!("layer kinds don't match the state"),
            };
            x.iter_mut().zip(&out).for_each(|(v, o)| *v += o);
            let mut hs = x.clone();
            rms_norm1p(&mut hs, &layer.post_norm, c.eps);
            let ht = Tensor::from_vec(hs, (n, h), &Device::Cpu)?;
            let g = mm(&layer.gate, &ht)?;
            let u = mm(&layer.up, &ht)?;
            let act: Vec<f32> = g.iter().zip(&u).map(|(g, u)| silu(*g) * u).collect();
            let down = mm(&layer.down, &Tensor::from_vec(act, (n, c.intermediate), &Device::Cpu)?)?;
            x.iter_mut().zip(&down).for_each(|(v, o)| *v += o);
        }
        let mut last = x[(n - 1) * h..].to_vec();
        rms_norm1p(&mut last, &self.norm, c.eps);
        st.last = last;
        st.pos += n;
        st.ids.extend_from_slice(ids);
        Ok(())
    }

    fn linear(&self, l: &Linear, ht: &Tensor, n: usize, conv: &mut [f32], state: &mut [f32]) -> Result<Vec<f32>> {
        let c = &self.cfg;
        let (cd, kw) = (c.conv_dim(), c.conv);
        let (kd, vd, heads) = (c.lin_k_dim, c.lin_v_dim, c.lin_v_heads);
        let qkv = mm(&l.qkv, ht)?;
        let z = mm(&l.z, ht)?;
        let b = mm(&l.b, ht)?;
        let a = mm(&l.a, ht)?;
        let scale = 1.0 / (kd as f32).sqrt();
        let mut core = vec![0f32; n * c.lin_v()];
        let mut mixed = vec![0f32; cd];
        let rep = heads / c.lin_k_heads;
        for t in 0..n {
            let input = &qkv[t * cd..(t + 1) * cd];
            for ch in 0..cd {
                let w = &l.conv[ch * kw..(ch + 1) * kw];
                let mut s = w[kw - 1] * input[ch];
                for j in 0..kw - 1 {
                    s += w[j] * conv[j * cd + ch];
                }
                mixed[ch] = silu(s);
            }
            // The convolution's memory moves on by one input.
            conv.copy_within(cd.., 0);
            conv[(kw - 2) * cd..].copy_from_slice(input);
            let (lk, lv) = (c.lin_k(), c.lin_v());
            let (qs, rest) = mixed.split_at_mut(lk);
            let (ks, vs) = rest.split_at_mut(lk);
            for kh in 0..c.lin_k_heads {
                l2norm(&mut qs[kh * kd..(kh + 1) * kd]);
                l2norm(&mut ks[kh * kd..(kh + 1) * kd]);
            }
            let _ = lv;
            for hh in 0..heads {
                let kh = hh / rep;
                let q = &qs[kh * kd..(kh + 1) * kd];
                let k = &ks[kh * kd..(kh + 1) * kd];
                let v = &vs[hh * vd..(hh + 1) * vd];
                let beta = sigmoid(b[t * heads + hh]);
                let decay = (l.neg_a[hh] * softplus(a[t * heads + hh] + l.dt_bias[hh])).exp();
                let s = &mut state[hh * kd * vd..(hh + 1) * kd * vd];
                let mut kv_mem = vec![0f32; vd];
                for (ki, row) in s.chunks_mut(vd).enumerate() {
                    let kk = k[ki];
                    for (m, sv) in kv_mem.iter_mut().zip(row.iter_mut()) {
                        *sv *= decay;
                        *m += *sv * kk;
                    }
                }
                let delta: Vec<f32> = v.iter().zip(&kv_mem).map(|(v, m)| (v - m) * beta).collect();
                let o = &mut core[t * c.lin_v() + hh * vd..t * c.lin_v() + (hh + 1) * vd];
                for (ki, row) in s.chunks_mut(vd).enumerate() {
                    let (kk, qk) = (k[ki], q[ki] * scale);
                    for ((sv, d), ov) in row.iter_mut().zip(&delta).zip(o.iter_mut()) {
                        *sv += kk * d;
                        *ov += *sv * qk;
                    }
                }
                // Gated RMSNorm: normed, times its weight, times silu of the gate.
                let ms = o.iter().map(|v| v * v).sum::<f32>() / vd as f32;
                let r = 1.0 / (ms + c.eps).sqrt();
                let zg = &z[t * c.lin_v() + hh * vd..t * c.lin_v() + (hh + 1) * vd];
                for ((ov, w), zv) in o.iter_mut().zip(&l.norm).zip(zg) {
                    *ov = *ov * r * w * silu(*zv);
                }
            }
        }
        mm(&l.out, &Tensor::from_vec(core, (n, c.lin_v()), &Device::Cpu)?)
    }

    fn rope(&self, x: &mut [f32], pos: usize) {
        let half = self.cfg.rotary_dim / 2;
        for i in 0..half {
            let (s, co) = (pos as f32 * self.inv_freq[i]).sin_cos();
            let (a, b) = (x[i], x[i + half]);
            x[i] = a * co - b * s;
            x[i + half] = b * co + a * s;
        }
    }

    fn attention(&self, f: &Full, ht: &Tensor, n: usize, start: usize, keys: &mut Vec<f32>, values: &mut Vec<f32>) -> Result<Vec<f32>> {
        let c = &self.cfg;
        let (hd, heads, kvh) = (c.head_dim, c.heads, c.kv_heads);
        let q = mm(&f.q, ht)?;
        let k = mm(&f.k, ht)?;
        let v = mm(&f.v, ht)?;
        for t in 0..n {
            let mut kt = k[t * kvh * hd..(t + 1) * kvh * hd].to_vec();
            rms_norm1p(&mut kt, &f.k_norm, c.eps);
            for head in kt.chunks_mut(hd) {
                self.rope(head, start + t);
            }
            keys.extend_from_slice(&kt);
            values.extend_from_slice(&v[t * kvh * hd..(t + 1) * kvh * hd]);
        }
        let scale = 1.0 / (hd as f32).sqrt();
        let rep = heads / kvh;
        let mut out = vec![0f32; n * heads * hd];
        for t in 0..n {
            let seen = start + t + 1;
            for hh in 0..heads {
                let base = t * heads * 2 * hd + hh * 2 * hd;
                let mut qh = q[base..base + hd].to_vec();
                let gate = &q[base + hd..base + 2 * hd];
                rms_norm1p(&mut qh, &f.q_norm, c.eps);
                self.rope(&mut qh, start + t);
                let kh = hh / rep;
                let mut w: Vec<f32> = (0..seen)
                    .map(|p| {
                        let kk = &keys[(p * kvh + kh) * hd..(p * kvh + kh + 1) * hd];
                        qh.iter().zip(kk).map(|(a, b)| a * b).sum::<f32>() * scale
                    })
                    .collect();
                let mx = w.iter().cloned().fold(f32::MIN, f32::max);
                let mut sum = 0.0;
                w.iter_mut().for_each(|x| {
                    *x = (*x - mx).exp();
                    sum += *x;
                });
                let o = &mut out[(t * heads + hh) * hd..(t * heads + hh + 1) * hd];
                for (p, wp) in w.iter().enumerate() {
                    let vv = &values[(p * kvh + kh) * hd..(p * kvh + kh + 1) * hd];
                    let wp = wp / sum;
                    o.iter_mut().zip(vv).for_each(|(a, b)| *a += wp * b);
                }
                o.iter_mut().zip(gate).for_each(|(a, g)| *a *= sigmoid(*g));
            }
        }
        mm(&f.o, &Tensor::from_vec(out, (n, heads * hd), &Device::Cpu)?)
    }

    /// The output scores of `ids` after the last token fed (the tied table's rows only).
    pub fn logits(&self, st: &State, ids: &[u32]) -> Result<Vec<f32>> {
        if st.last.is_empty() {
            bail!("nothing fed yet");
        }
        let h = self.cfg.hidden;
        let rows = self.rows(ids)?;
        Ok(rows.chunks(h).map(|r| r.iter().zip(&st.last).map(|(a, b)| a * b).sum()).collect())
    }
}

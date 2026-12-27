//! The maths reader's network on the processor (candle): a 12-layer vision transformer reads a
//! 384×384 picture of the maths as 24×24 patches, and a 6-layer text decoder writes its LaTeX
//! one token at a time, keeping what it has already worked out (a key-value cache) so each
//! token costs one step. Matches the published network to 2e-5 (checked against ONNX Runtime
//! when the weights were made).

use anyhow::{anyhow, Result};
use candle_core::{DType, Device, Tensor, D};
use std::collections::HashMap;

const SIZE: usize = 384;
const PATCH: usize = 16;
const ENC_DIM: usize = 384;
const ENC_HEADS: usize = 6;
const ENC_LAYERS: usize = 12;
const DEC_DIM: usize = 256;
const DEC_HEADS: usize = 8;
const DEC_LAYERS: usize = 6;
/// Where a written formula starts and ends.
const START: u32 = 1;
const END: u32 = 2;
/// Longest formula written, in tokens.
const MAX_TOKENS: usize = 400;

pub struct Net {
    w: HashMap<String, Tensor>,
}

impl Net {
    pub fn load(bytes: &[u8]) -> Result<Net> {
        let raw = candle_core::safetensors::load_buffer(bytes, &Device::Cpu)?;
        let mut w = HashMap::new();
        for (k, v) in raw {
            w.insert(k, v.to_dtype(DType::F32)?);
        }
        Ok(Net { w })
    }

    fn t(&self, name: &str) -> Result<&Tensor> {
        self.w.get(name).ok_or_else(|| anyhow!("the maths reader's weights have no {name}"))
    }

    fn linear(&self, x: &Tensor, p: &str) -> Result<Tensor> {
        Ok(x.broadcast_matmul(self.t(&format!("{p}.weight"))?)?.broadcast_add(self.t(&format!("{p}.bias"))?)?)
    }

    fn norm(&self, x: &Tensor, p: &str, eps: f32) -> Result<Tensor> {
        Ok(candle_nn::ops::layer_norm(x, self.t(&format!("{p}.weight"))?, self.t(&format!("{p}.bias"))?, eps)?)
    }

    /// The picture's features: `pixels` is 3×384×384, scaled to -1..1.
    pub fn encode(&self, pixels: &Tensor) -> Result<Tensor> {
        let g = SIZE / PATCH;
        // Patches in rows, each its 3×16×16 values: the patch convolution as one product.
        let p = pixels.reshape((3, g, PATCH, g, PATCH))?.permute((1, 3, 0, 2, 4))?.contiguous()?.reshape((g * g, 3 * PATCH * PATCH))?;
        let conv = self.t("enc.embeddings.patch_embeddings.projection.weight")?.reshape((ENC_DIM, 3 * PATCH * PATCH))?;
        let e = p.matmul(&conv.t()?)?.broadcast_add(self.t("enc.embeddings.patch_embeddings.projection.bias")?)?;
        let cls = self.t("enc.embeddings.cls_token")?.reshape((1, ENC_DIM))?;
        let dist = self.t("enc.embeddings.distillation_token")?.reshape((1, ENC_DIM))?;
        let mut h = Tensor::cat(&[&cls, &dist, &e], 0)?.broadcast_add(&self.t("enc.embeddings.position_embeddings")?.squeeze(0)?)?;
        for i in 0..ENC_LAYERS {
            let pre = format!("enc.encoder.layer.{i}.");
            let y = self.norm(&h, &format!("{pre}layernorm_before"), 1e-12)?;
            let q = self.linear(&y, &format!("{pre}attention.attention.query"))?;
            let k = self.linear(&y, &format!("{pre}attention.attention.key"))?;
            let v = self.linear(&y, &format!("{pre}attention.attention.value"))?;
            let a = attention(&q, &k, &v, ENC_HEADS, false)?;
            h = (h + self.linear(&a, &format!("{pre}attention.output.dense"))?)?;
            let y = self.norm(&h, &format!("{pre}layernorm_after"), 1e-12)?;
            let m = self.linear(&y, &format!("{pre}intermediate.dense"))?.gelu_erf()?;
            h = (h + self.linear(&m, &format!("{pre}output.dense"))?)?;
        }
        self.norm(&h, "enc.layernorm", 1e-12)
    }

    /// The token numbers of the formula in the picture's features, greedily.
    pub fn decode(&self, enc: &Tensor) -> Result<Vec<u32>> {
        // The picture's keys and values for each layer's cross-attention, worked out once.
        let mut cross = vec![];
        for i in 0..DEC_LAYERS {
            let pre = format!("dec.layers.{i}.encoder_attn.");
            cross.push((self.linear(enc, &format!("{pre}k_proj"))?, self.linear(enc, &format!("{pre}v_proj"))?));
        }
        let mut cache: Vec<Option<(Tensor, Tensor)>> = vec![None; DEC_LAYERS];
        let embed = self.t("dec.embed_tokens.weight")?;
        let pos = self.t("dec.embed_positions.weight")?;
        let head = self.t("dec.output_projection.weight")?;
        let mut out = vec![];
        let mut tok = START;
        for step in 0..MAX_TOKENS {
            // Positions are offset by 2 in this decoder.
            let x = (embed.get(tok as usize)? * (DEC_DIM as f64).sqrt())?.broadcast_add(&pos.get(step + 2)?)?.unsqueeze(0)?;
            let mut x = self.norm(&x, "dec.layernorm_embedding", 1e-5)?;
            for i in 0..DEC_LAYERS {
                let pre = format!("dec.layers.{i}.");
                let q = self.linear(&x, &format!("{pre}self_attn.q_proj"))?;
                let k = self.linear(&x, &format!("{pre}self_attn.k_proj"))?;
                let v = self.linear(&x, &format!("{pre}self_attn.v_proj"))?;
                let (k, v) = match cache[i].take() {
                    Some((pk, pv)) => (Tensor::cat(&[&pk, &k], 0)?, Tensor::cat(&[&pv, &v], 0)?),
                    None => (k, v),
                };
                let a = attention(&q, &k, &v, DEC_HEADS, false)?;
                cache[i] = Some((k, v));
                x = self.norm(&(x + self.linear(&a, &format!("{pre}self_attn.out_proj"))?)?, &format!("{pre}self_attn_layer_norm"), 1e-5)?;
                let q = self.linear(&x, &format!("{pre}encoder_attn.q_proj"))?;
                let a = attention(&q, &cross[i].0, &cross[i].1, DEC_HEADS, false)?;
                x = self.norm(&(x + self.linear(&a, &format!("{pre}encoder_attn.out_proj"))?)?, &format!("{pre}encoder_attn_layer_norm"), 1e-5)?;
                let m = self.linear(&self.linear(&x, &format!("{pre}fc1"))?.relu()?, &format!("{pre}fc2"))?;
                x = self.norm(&(x + m)?, &format!("{pre}final_layer_norm"), 1e-5)?;
            }
            let logits = x.matmul(head)?.squeeze(0)?;
            tok = logits.argmax(D::Minus1)?.to_scalar::<u32>()?;
            if tok == END {
                break;
            }
            out.push(tok);
        }
        Ok(out)
    }
}

/// Scaled dot-product attention over heads; `q` is T×D, `k` and `v` S×D.
fn attention(q: &Tensor, k: &Tensor, v: &Tensor, heads: usize, _causal: bool) -> Result<Tensor> {
    let (t, d) = q.dims2()?;
    let s = k.dims2()?.0;
    let hd = d / heads;
    let q = (q.reshape((t, heads, hd))?.transpose(0, 1)? / (hd as f64).sqrt())?.contiguous()?;
    let k = k.reshape((s, heads, hd))?.transpose(0, 1)?.contiguous()?;
    let v = v.reshape((s, heads, hd))?.transpose(0, 1)?.contiguous()?;
    let a = candle_nn::ops::softmax_last_dim(&q.matmul(&k.t()?)?)?;
    Ok(a.matmul(&v)?.transpose(0, 1)?.contiguous()?.reshape((t, d))?)
}

/// A picture as the network's input: resized to 384×384 (bicubic), each channel scaled to -1..1.
pub fn pixels(img: &image::RgbaImage) -> Result<Tensor> {
    let rgb = image::DynamicImage::ImageRgba8(img.clone()).to_rgb8();
    let small = image::imageops::resize(&rgb, SIZE as u32, SIZE as u32, image::imageops::FilterType::CatmullRom);
    let mut data = vec![0f32; 3 * SIZE * SIZE];
    for (x, y, p) in small.enumerate_pixels() {
        for c in 0..3 {
            data[c * SIZE * SIZE + y as usize * SIZE + x as usize] = p[c] as f32 / 127.5 - 1.0;
        }
    }
    Ok(Tensor::from_vec(data, (3, SIZE, SIZE), &Device::Cpu)?)
}

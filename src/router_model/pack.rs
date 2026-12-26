//! Packs a Hugging Face open-model folder (config.json, tokenizer.json, safetensors) into the one
//! GGUF file [`super::open-model::Model`] reads: the text layers only, the large matrices quantized
//! to the type asked for, the token table to its own type, everything small kept as f32, with the
//! tokenizer and the sizes in the metadata.

use super::open-model::{Config, KEY_LAYERS, KEY_TOKENIZER, KEY_VERSION};
use anyhow::{anyhow, bail, Context, Result};
use candle_core::quantized::{gguf_file, GgmlDType, QTensor};
use candle_core::{DType, Device};
use std::path::Path;

pub fn dtype(name: &str) -> Result<GgmlDType> {
    Ok(match name.to_lowercase().as_str() {
        "f32" => GgmlDType::F32,
        "f16" => GgmlDType::F16,
        "q8_0" => GgmlDType::Q8_0,
        "q6k" => GgmlDType::Q6K,
        "q5k" => GgmlDType::Q5K,
        "q4k" => GgmlDType::Q4K,
        "q3k" => GgmlDType::Q3K,
        "q2k" => GgmlDType::Q2K,
        other => bail!("unknown type {other}"),
    })
}

/// The name inside the file, or None for tensors the text model doesn't use.
fn short_name(name: &str) -> Option<&str> {
    let n = name.strip_prefix("model.language_model.").or_else(|| name.strip_prefix("model."))?;
    (!n.starts_with("visual.")).then_some(n)
}

/// Writes `out` from the folder `src`; returns the file's size in bytes.
pub fn pack(src: &Path, out: &Path, matrices: GgmlDType, embed: GgmlDType, version: &str) -> Result<u64> {
    let cfg_json: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(src.join("config.json"))?)?;
    let cfg = Config::from_hf(&cfg_json)?;
    let tokenizer = std::fs::read_to_string(src.join("tokenizer.json")).context("tokenizer.json")?;
    let mut files: Vec<_> = std::fs::read_dir(src)?
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| p.extension().is_some_and(|x| x == "safetensors"))
        .collect();
    files.sort();
    if files.is_empty() {
        bail!("no safetensors in {}", src.display());
    }
    // SAFETY: the files are only read, and not changed while this runs.
    let st = unsafe { candle_core::safetensors::MmapedSafetensors::multi(&files)? };
    let mut tensors: Vec<(String, QTensor)> = vec![];
    for (name, _) in st.tensors() {
        let Some(short) = short_name(&name) else { continue };
        let t = st.load(&name, &Device::Cpu)?.to_dtype(DType::F32)?;
        let dims = t.dims().to_vec();
        let q = if short.ends_with("conv1d.weight") {
            QTensor::quantize(&t.reshape((dims[0], dims[2]))?, GgmlDType::F32)?
        } else if dims.len() == 2 {
            let want = if short == "embed_tokens.weight" { embed } else { matrices };
            let ty = if dims[1] % want.block_size() == 0 {
                want
            } else if dims[1] % GgmlDType::Q8_0.block_size() == 0 {
                GgmlDType::Q8_0
            } else {
                GgmlDType::F16
            };
            QTensor::quantize(&t, ty)?
        } else {
            QTensor::quantize(&t.flatten_all()?, GgmlDType::F32)?
        };
        tensors.push((short.to_string(), q));
    }
    tensors.sort_by(|a, b| a.0.cmp(&b.0));
    if !tensors.iter().any(|(n, _)| n == "embed_tokens.weight") {
        bail!("no embed_tokens.weight in {}", src.display());
    }
    let layers: String = cfg.full.iter().map(|&f| if f { 'f' } else { 'l' }).collect();
    let mut meta: Vec<(String, gguf_file::Value)> = cfg.numbers().into_iter().map(|(k, v)| (k.to_string(), gguf_file::Value::F64(v))).collect();
    meta.push((KEY_LAYERS.into(), gguf_file::Value::String(layers)));
    meta.push((KEY_TOKENIZER.into(), gguf_file::Value::String(tokenizer)));
    meta.push((KEY_VERSION.into(), gguf_file::Value::String(version.into())));
    let meta_refs: Vec<(&str, &gguf_file::Value)> = meta.iter().map(|(k, v)| (k.as_str(), v)).collect();
    let tensor_refs: Vec<(&str, &QTensor)> = tensors.iter().map(|(k, v)| (k.as_str(), v)).collect();
    let tmp = out.with_extension("part");
    {
        let mut f = std::io::BufWriter::new(std::fs::File::create(&tmp)?);
        gguf_file::write(&mut f, &meta_refs, &tensor_refs).map_err(|e| anyhow!("writing {}: {e}", out.display()))?;
        use std::io::Write;
        f.flush()?;
    }
    std::fs::rename(&tmp, out)?;
    Ok(std::fs::metadata(out)?.len())
}

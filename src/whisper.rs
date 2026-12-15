//! Local speech-to-text: OpenAI's Whisper (base.en) running on the CPU through candle, in pure
//! Rust. The model (~290 MB) is downloaded once from Hugging Face on first start.

use crate::ui_state::UiHandle;
use anyhow::{anyhow, Context, Result};
use candle_core::{Device, IndexOp, Tensor};
use candle_nn::VarBuilder;
use candle_transformers::models::whisper::{self as m, audio, Config};
use std::io::{Read, Write};
use std::path::Path;
use tokenizers::Tokenizer;

const REPO: &str = "https://huggingface.co/openai/whisper-base.en/resolve/main";
const FILES: &[&str] = &["config.json", "tokenizer.json", "model.safetensors"];
const MAX_TOKENS: usize = 128;

pub struct Stt {
    model: m::model::Whisper,
    tokenizer: Tokenizer,
    filters: Vec<f32>,
    suppress: Tensor,
    device: Device,
    sot: u32,
    eot: u32,
    no_timestamps: u32,
}

/// Download any missing model files into `dir`.
pub fn ensure_model(dir: &Path, ui: &UiHandle) -> Result<()> {
    std::fs::create_dir_all(dir)?;
    for f in FILES {
        let path = dir.join(f);
        if path.exists() {
            continue;
        }
        ui.log(format!("Ears: downloading speech model file {f} (one-time)…"));
        let url = format!("{REPO}/{f}");
        let resp = ureq::get(&url)
            .call()
            .with_context(|| format!("download {url}"))?;
        let total: u64 = resp
            .headers()
            .get("content-length")
            .and_then(|v| v.to_str().ok())
            .and_then(|v| v.parse().ok())
            .unwrap_or(0);
        let tmp = dir.join(format!("{f}.part"));
        let mut out = std::fs::File::create(&tmp)?;
        let mut reader = resp.into_body().into_with_config().limit(u64::MAX).reader();
        let mut buf = vec![0u8; 1 << 16];
        let (mut done, mut next_report) = (0u64, 10u64);
        loop {
            let n = reader.read(&mut buf)?;
            if n == 0 {
                break;
            }
            out.write_all(&buf[..n])?;
            done += n as u64;
            if total > 0 && done * 100 / total >= next_report {
                ui.status(format!("Downloading speech model… {}%", done * 100 / total));
                next_report += 10;
            }
        }
        out.flush()?;
        drop(out);
        std::fs::rename(&tmp, &path)?;
    }
    Ok(())
}

impl Stt {
    pub fn load(dir: &Path) -> Result<Stt> {
        let device = Device::Cpu;
        let config: Config = serde_json::from_str(&std::fs::read_to_string(dir.join("config.json"))?)?;
        let tokenizer =
            Tokenizer::from_file(dir.join("tokenizer.json")).map_err(|e| anyhow!("tokenizer: {e}"))?;
        let vb = unsafe {
            VarBuilder::from_mmaped_safetensors(&[dir.join("model.safetensors")], m::DTYPE, &device)?
        };
        let model = m::model::Whisper::load(&vb, config.clone())?;
        let tok = |s: &str| {
            tokenizer
                .token_to_id(s)
                .ok_or_else(|| anyhow!("token {s} missing from tokenizer"))
        };
        let sot = tok(m::SOT_TOKEN)?;
        let eot = tok(m::EOT_TOKEN)?;
        let no_timestamps = tok(m::NO_TIMESTAMPS_TOKEN)?;

        // Only allow ordinary text tokens and end-of-text: suppress special/timestamp tokens and
        // whatever the model config lists.
        let suppress: Vec<f32> = (0..config.vocab_size as u32)
            .map(|i| {
                if i > eot || config.suppress_tokens.contains(&i) {
                    f32::NEG_INFINITY
                } else {
                    0.0
                }
            })
            .collect();
        let suppress = Tensor::new(suppress.as_slice(), &device)?;
        let filters = mel_filters(config.num_mel_bins, m::N_FFT, m::SAMPLE_RATE);

        Ok(Stt {
            model,
            tokenizer,
            filters,
            suppress,
            device,
            sot,
            eot,
            no_timestamps,
        })
    }

    /// Transcribe mono 16 kHz audio (at most ~15 s).
    pub fn transcribe(&mut self, pcm: &[f32]) -> Result<String> {
        let cfg = &self.model.config;
        let n_mels = cfg.num_mel_bins;
        let mel = audio::pcm_to_mel(cfg, pcm, &self.filters);
        let frames = mel.len() / n_mels;
        let mel = Tensor::from_vec(mel, (1, n_mels, frames), &self.device)?;
        // The encoder expects exactly one 30 s window (3000 frames); pcm_to_mel pads with silence.
        let mel = if frames >= m::N_FRAMES {
            mel.narrow(2, 0, m::N_FRAMES)?
        } else {
            let pad = Tensor::zeros((1, n_mels, m::N_FRAMES - frames), candle_core::DType::F32, &self.device)?;
            Tensor::cat(&[&mel, &pad], 2)?
        };

        let features = self.model.encoder.forward(&mel, true)?;
        let mut tokens: Vec<u32> = vec![self.sot, self.no_timestamps];
        let limit = MAX_TOKENS.min(cfg.max_target_positions.saturating_sub(4));
        for i in 0..limit {
            let input = Tensor::new(tokens.as_slice(), &self.device)?.unsqueeze(0)?;
            let ys = self.model.decoder.forward(&input, &features, i == 0)?;
            let (_, seq_len, _) = ys.dims3()?;
            let logits = self
                .model
                .decoder
                .final_linear(&ys.i((..1, seq_len - 1..))?)?
                .i(0)?
                .i(0)?;
            let logits = logits.broadcast_add(&self.suppress)?;
            let v: Vec<f32> = logits.to_vec1()?;
            let next = v
                .iter()
                .enumerate()
                .max_by(|a, b| a.1.total_cmp(b.1))
                .map(|(i, _)| i as u32)
                .unwrap_or(self.eot);
            if next == self.eot {
                break;
            }
            tokens.push(next);
            if repeating(&tokens[2..]) {
                break;
            }
        }
        let text = self
            .tokenizer
            .decode(&tokens[2..], true)
            .map_err(|e| anyhow!("decode: {e}"))?;
        Ok(text.trim().to_string())
    }
}

/// Stop runaway decoding loops ("the the the the …").
fn repeating(t: &[u32]) -> bool {
    for n in 1..=4 {
        if t.len() >= n * 4 {
            let tail = &t[t.len() - n..];
            if (2..=4).all(|k| &t[t.len() - k * n..t.len() - (k - 1) * n] == tail) {
                return true;
            }
        }
    }
    false
}

/// Slaney-style mel filterbank, identical to `librosa.filters.mel(sr, n_fft, n_mels)` which
/// Whisper was trained with. Row-major [n_mels][n_fft/2 + 1].
pub fn mel_filters(n_mels: usize, n_fft: usize, sr: usize) -> Vec<f32> {
    let n_freqs = n_fft / 2 + 1;
    let f_sp = 200.0 / 3.0;
    let min_log_hz = 1000.0;
    let min_log_mel = min_log_hz / f_sp;
    let logstep = (6.4f64).ln() / 27.0;
    let hz_to_mel = |f: f64| {
        if f < min_log_hz {
            f / f_sp
        } else {
            min_log_mel + (f / min_log_hz).ln() / logstep
        }
    };
    let mel_to_hz = |m: f64| {
        if m < min_log_mel {
            f_sp * m
        } else {
            min_log_hz * (logstep * (m - min_log_mel)).exp()
        }
    };
    let fmax = sr as f64 / 2.0;
    let fft_freqs: Vec<f64> = (0..n_freqs).map(|i| i as f64 * fmax / (n_freqs - 1) as f64).collect();
    let (mmin, mmax) = (hz_to_mel(0.0), hz_to_mel(fmax));
    let mel_f: Vec<f64> = (0..n_mels + 2)
        .map(|i| mel_to_hz(mmin + (mmax - mmin) * i as f64 / (n_mels + 1) as f64))
        .collect();

    let mut w = vec![0f32; n_mels * n_freqs];
    for i in 0..n_mels {
        let (lo, ce, hi) = (mel_f[i], mel_f[i + 1], mel_f[i + 2]);
        let enorm = 2.0 / (hi - lo);
        for (k, &f) in fft_freqs.iter().enumerate() {
            let lower = (f - lo) / (ce - lo);
            let upper = (hi - f) / (hi - ce);
            let v = lower.min(upper).max(0.0) * enorm;
            w[i * n_freqs + k] = v as f32;
        }
    }
    w
}

/// Whisper invents these from noise; never treat them as speech.
pub fn is_hallucination(text: &str) -> bool {
    let t = text.trim().to_lowercase();
    let t = t.trim_matches(|c: char| !c.is_alphanumeric());
    if t.is_empty() || text.trim_start().starts_with('[') || text.trim_start().starts_with('(') {
        return true;
    }
    const JUNK: &[&str] = &[
        "you", "thank you", "thanks", "thanks for watching", "thank you for watching",
        "bye", "okay", "ok", "um", "uh", "hmm", "so", "oh", "ah", "the", "i", "blank_audio",
        "please subscribe", "subscribe",
    ];
    JUNK.contains(&t)
}

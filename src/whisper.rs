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
/// Silence kept after the speech (100 frames = 1 s) so the model hears the sentence end.
const TAIL_FRAMES: usize = 100;
/// Shortest encoder input (3 s); very short windows make the model unreliable.
const MIN_FRAMES: usize = 300;
/// "Previous text" shown to the decoder before each utterance. It biases recognition towards
/// computer commands and app names without being transcribed itself.
const PROMPT: &str = " Open Chrome. Click the search bar, type YouTube and press Enter. Scroll down. Switch to Spotify. A little more. Close this tab.";

pub struct Stt {
    model: m::model::Whisper,
    tokenizer: Tokenizer,
    filters: Vec<f32>,
    suppress: Tensor,
    device: Device,
    sot: u32,
    eot: u32,
    no_timestamps: u32,
    /// `<|startofprev|>` plus the prompt tokens (empty with PANORAM_NO_PROMPT set).
    prompt: Vec<u32>,
    /// `<|nospeech|>`: how likely Whisper thinks the audio has no speech at all.
    no_speech: Option<u32>,
    /// That likelihood for the last transcription (0 to 1).
    last_no_speech: f32,
}

/// Download any missing model files into `dir`.
pub fn ensure_model(dir: &Path, ui: &UiHandle) -> Result<()> {
    std::fs::create_dir_all(dir)?;
    for f in FILES {
        let path = dir.join(f);
        if path.exists() {
            continue;
        }
        ui.log(format!("Downloading the speech model ({f}, one time only)…"));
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
        let prompt = if std::env::var_os("PANORAM_NO_PROMPT").is_some() {
            Vec::new()
        } else {
            let enc = tokenizer
                .encode(PROMPT, false)
                .map_err(|e| anyhow!("tokenizer: {e}"))?;
            std::iter::once(tok("<|startofprev|>")?)
                .chain(enc.get_ids().iter().copied())
                .collect()
        };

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

        let no_speech = m::NO_SPEECH_TOKENS.iter().find_map(|t| tokenizer.token_to_id(t));
        Ok(Stt {
            model,
            tokenizer,
            filters,
            suppress,
            device,
            sot,
            eot,
            no_timestamps,
            prompt,
            no_speech,
            last_no_speech: 0.0,
        })
    }

    /// How likely the last transcribed audio had no speech in it (0 to 1), as Whisper judges it.
    /// A tap on the mic or a thud can still come out as words (often the start of [`PROMPT`]).
    pub fn no_speech_prob(&self) -> f32 {
        self.last_no_speech
    }

    /// Transcribe mono 16 kHz audio (at most ~15 s).
    ///
    /// Fast path: encode only the spoken audio plus a short silent tail instead of Whisper's full
    /// 30 s window (pcm_to_mel pads with at least 30 s of silence); a 2 s command encodes several
    /// times faster. But Whisper was trained on full windows, and on a trimmed one it sometimes
    /// repeats what was said ("Make him prettier. Make him prettier. …" for one "make him
    /// prettier"). So the moment the text starts repeating itself, the trimmed attempt is dropped
    /// and the audio is transcribed again on the full window, which is trusted: if it still hears
    /// the phrase twice, it was said twice.
    pub fn transcribe(&mut self, pcm: &[f32]) -> Result<String> {
        let cfg = &self.model.config;
        let n_mels = cfg.num_mel_bins;
        let mel = audio::pcm_to_mel(cfg, pcm, &self.filters);
        let frames = mel.len() / n_mels;
        let mel = Tensor::from_vec(mel, (1, n_mels, frames), &self.device)?;
        let full = m::N_FRAMES.min(frames);
        let speech = pcm.len() / m::HOP_LENGTH;
        let trimmed = ((speech + TAIL_FRAMES).div_ceil(2) * 2).clamp(MIN_FRAMES, m::N_FRAMES).min(frames);
        let force_full = std::env::var_os("PANORAM_FULL_WINDOW").is_some();

        let tokens = match (trimmed < full && !force_full).then(|| self.decode(&mel.narrow(2, 0, trimmed)?, false)) {
            Some(Ok(Some(t))) => t,
            Some(Err(e)) => return Err(e),
            // Repeating itself on the trimmed window (or no trimmed attempt): full window.
            _ => self.decode(&mel.narrow(2, 0, full)?, true)?.unwrap_or_default(),
        };
        let text = self.tokenizer.decode(&tokens, true).map_err(|e| anyhow!("decode: {e}"))?;
        Ok(text.trim().to_string())
    }

    /// Greedy decoding of one encoder window. Returns the text tokens, or None when `trusted` is
    /// false and the text started repeating itself (the caller retries on the full window). On
    /// a trusted window a runaway loop is cut back to its first copy, so it can never run on to
    /// the token limit.
    fn decode(&mut self, mel: &Tensor, trusted: bool) -> Result<Option<Vec<u32>>> {
        let cfg = &self.model.config;
        let features = self.model.encoder.forward(mel, true)?;
        // A short "previous text" of typical commands nudges the decoder towards command words.
        let mut tokens: Vec<u32> = self.prompt.clone();
        let start = tokens.len() + 2;
        tokens.extend([self.sot, self.no_timestamps]);
        let limit = MAX_TOKENS.min(cfg.max_target_positions.saturating_sub(4));
        for i in 0..limit {
            let input = Tensor::new(tokens.as_slice(), &self.device)?.unsqueeze(0)?;
            let ys = self.model.decoder.forward(&input, &features, i == 0)?;
            let (_, seq_len, _) = ys.dims3()?;
            if i == 0 {
                // At the start-of-transcript position Whisper also predicts "no speech here".
                self.last_no_speech = match self.no_speech {
                    Some(ns) => {
                        let at = self.model.decoder.final_linear(&ys.i((..1, start - 2..start - 1))?)?.i(0)?.i(0)?;
                        let p = candle_nn::ops::softmax_last_dim(&at.to_dtype(candle_core::DType::F32)?)?;
                        p.i(ns as usize)?.to_scalar::<f32>()?
                    }
                    None => 0.0,
                };
            }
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
            let text = &tokens[start..];
            if !trusted && repeats(text, 2).is_some() {
                return Ok(None);
            }
            if let Some(n) = repeats(text, 3) {
                // A loop even on the full window: keep the first copy only.
                let copies = if n <= 2 { 4 } else { 3 };
                tokens.truncate(tokens.len() - (copies - 1) * n);
                break;
            }
        }
        Ok(Some(tokens[start..].to_vec()))
    }
}

/// If the text ends with a block of tokens repeated back to back `reps` times, the block's
/// length. Blocks of one or two tokens ("the the") need at least 4 repeats, since short words
/// legitimately double up ("very very", "no no").
fn repeats(t: &[u32], reps: usize) -> Option<usize> {
    (1..=24).find(|&n| {
        let reps = if n <= 2 { reps.max(4) } else { reps };
        t.len() >= n * reps && {
            let tail = &t[t.len() - n..];
            (2..=reps).all(|k| &t[t.len() - k * n..t.len() - (k - 1) * n] == tail)
        }
    })
}

#[cfg(test)]
mod tests {
    use super::repeats;

    #[test]
    fn spots_repetition() {
        // "Make him prettier." as 5 tokens, twice, then three times.
        let once = [1, 2, 3, 4, 5];
        let twice: Vec<u32> = once.iter().chain(once.iter()).copied().collect();
        assert_eq!(repeats(&once, 2), None);
        assert_eq!(repeats(&twice, 2), Some(5));
        assert_eq!(repeats(&twice, 3), None);
        let thrice: Vec<u32> = twice.iter().chain(once.iter()).copied().collect();
        assert_eq!(repeats(&thrice, 3), Some(5));
        // "very very" is fine; "the the the the" is a loop.
        assert_eq!(repeats(&[7, 9, 9], 2), None);
        assert_eq!(repeats(&[9, 9, 9, 9], 2), Some(1));
    }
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

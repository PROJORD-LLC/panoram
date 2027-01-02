//! Pano's own wake-word model (plan part K): hears "Pano" or "Hey Pano" at the start of a stretch
//! of speech, on the processor, in a few milliseconds, where the Whisper name check (sleep.rs)
//! transcribes it. Trained by projord-ai's `training/wake` (its README has the design and the
//! numbers), from the owner's recordings and Pano's own voices (`--say-mixed`), with nothing
//! pretrained inside.
//!
//! The model reads the same filterbank features as the voice print (voiceprint.rs `fbank`) over the
//! first two seconds of a stretch, as (1, 1, 80, 198), and gives one number; sigmoid of it at or
//! above the threshold stored in the file (`wake.threshold`) means the name was said at the start.
//! It runs on Panoram's own engine (neural/), on the processor only: the graphics card stays
//! asleep with Pano.
//!
//! It sits beside the Whisper check, never in place of it, until it has passed its gate and the
//! owner has chosen (add-then-remove rule). [`mode`] says which runs:
//!
//! - `Whisper`: today's check alone. Always, while no model is published (`SHA256` empty), when
//!   it isn't downloaded yet, or when Pano has been given another name (name.rs), which the model
//!   doesn't know.
//! - `Both`: the model first; only what it takes for the name goes to Whisper, whose check then
//!   decides. The default once a model is here: talk nearby costs the model's milliseconds instead
//!   of Whisper's, and it wakes for nothing today's check wouldn't.
//! - `Model`: the model alone decides. Whisper is loaded only once the name is heard, for the
//!   request after it, so asleep it isn't in memory at all. For the owner's choice after
//!   `Panoram --wake-check` (PANORAM_WAKE=model).

use crate::voiceprint::{self, Fft};
use anyhow::{anyhow, bail, Context, Result};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};

pub const FILE: &str = "wake.onnx";
/// Projord's download server; the file goes up with scripts/upload-parts.py (README in
/// projord-ai training/wake).
pub const REPO: &str = "https://builds.projord.com/models/wake-pano";
/// The published model's SHA-256. Empty until a model passes its gate and is uploaded: nothing is
/// downloaded and the Whisper check runs, as today.
pub const SHA256: &str = "";

/// The first two seconds of a stretch, as the Whisper check reads (sleep.rs `HEAD_S`).
pub const HEAD: usize = 32_000;
/// 10 ms frames in [`HEAD`]: 1 + (32,000 - 400) / 160.
pub const FRAMES: usize = 1 + (HEAD - voiceprint::FRAME) / voiceprint::HOP;
const MELS: usize = voiceprint::MELS;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Mode {
    Whisper,
    Both,
    Model,
}

impl Mode {
    pub fn name(self) -> &'static str {
        match self {
            Mode::Whisper => "Whisper alone",
            Mode::Both => "the model, then Whisper",
            Mode::Model => "the model alone",
        }
    }
}

/// Which check runs, given whether a model could be loaded. PANORAM_WAKE=whisper, both or model
/// chooses for checks (`--wake-check`, `--wake-bench`); a choice that needs a model falls back to
/// Whisper without one.
pub fn mode(have_model: bool) -> Mode {
    match (std::env::var("PANORAM_WAKE").as_deref(), have_model) {
        (_, false) | (Ok("whisper"), _) => Mode::Whisper,
        (Ok("model"), true) => Mode::Model,
        _ => Mode::Both,
    }
}

pub fn dir() -> PathBuf {
    crate::config::models_dir().join("wake")
}

fn published() -> crate::fetch::File {
    crate::fetch::File::new(FILE, dir().join(FILE), SHA256).locked()
}

/// The model to use, if there is one: PANORAM_WAKE_MODEL names a file to try (a run from the
/// trainer, before it's published); otherwise the published one, once it's downloaded and
/// checked; a newer version from Projord's signed model updates comes first (updates.rs).
/// Starts the download in the background the first time
/// it's missing, so the next sleep has it; this one uses Whisper.
pub fn load() -> Option<Model> {
    if let Ok(p) = std::env::var("PANORAM_WAKE_MODEL") {
        return match Model::load(Path::new(&p)) {
            Ok(m) => Some(m),
            Err(e) => {
                eprintln!("wake model {p}: {e:#}");
                None
            }
        };
    }
    // A newer version from Projord (updates.rs) goes into use here, as Pano goes to sleep.
    crate::updates::take(&crate::updates::WAKE);
    if let Some(p) = crate::updates::file(&crate::updates::WAKE, FILE) {
        match Model::load(&p) {
            Ok(m) => return Some(m),
            Err(e) => crate::updates::refuse(&crate::updates::WAKE, &e),
        }
    }
    if SHA256.is_empty() {
        return None;
    }
    let f = published();
    if crate::fetch::is_checked(&f) {
        match Model::load(&f.to) {
            Ok(m) => return Some(m),
            Err(e) => crate::logs::append("note", &format!("Pano's name model didn't load ({e:#}); using the speech model.")),
        }
        return None;
    }
    fetch_soon();
    None
}

/// Downloads the published model in the background, once per run.
fn fetch_soon() {
    static STARTED: AtomicBool = AtomicBool::new(false);
    if STARTED.swap(true, Ordering::Relaxed) {
        return;
    }
    let _ = std::thread::Builder::new().name("wake model".into()).spawn(|| {
        let stop = AtomicBool::new(false);
        let sources = crate::own_models::sources(REPO); // gate: fetch::get checks each source
        let sources: Vec<&str> = sources.iter().map(String::as_str).collect();
        if let Err(e) = crate::fetch::get("Pano's name model", &sources, &[published()], &stop, &|_| {}) { // gate: fetch::get checks each source
            crate::logs::append("note", &format!("Pano's name model didn't download ({e:#}); the speech model listens for the name."));
        }
    });
}

/// The wake-word model on Panoram's engine, on the processor.
pub struct Model {
    engine: crate::neural::Engine,
    threshold: f32,
    banks: Vec<f32>,
    fft: Fft,
    x: Vec<f32>,
}

impl Model {
    pub fn load(path: &Path) -> Result<Model> {
        // Opened into memory: Projord's own models are locked on disk (own_models.rs).
        let bytes = crate::own_models::read(path).with_context(|| format!("reading {}", path.display()))?;
        Model::from_bytes(&bytes)
    }

    pub fn from_bytes(bytes: &[u8]) -> Result<Model> {
        let (engine, mut taken) = crate::neural::Engine::load_taking(bytes, &["wake.threshold"], true)?;
        let threshold = match taken.remove("wake.threshold").as_deref() {
            Some([t]) if (0.0..=1.0).contains(t) => *t,
            _ => bail!("the model has no threshold"),
        };
        let inputs = engine.inputs();
        if inputs.len() != 1 || inputs[0].0 != "x" || inputs[0].1 != [1, 1, MELS, FRAMES] {
            bail!("the model takes {inputs:?}, not x of [1, 1, {MELS}, {FRAMES}]");
        }
        Ok(Model { engine, threshold, banks: voiceprint::mel_banks(), fft: Fft::new(voiceprint::FFT), x: vec![0.0; MELS * FRAMES] })
    }

    pub fn threshold(&self) -> f32 {
        self.threshold
    }

    /// How sure it is that the first two seconds of `pcm16` (16 kHz mono) start with the name,
    /// from 0 to 1.
    pub fn score(&mut self, pcm16: &[f32]) -> Result<f32> {
        features(&pcm16[..pcm16.len().min(HEAD)], &self.banks, &self.fft, &mut self.x);
        let out = self.engine.run_once(&[("x", &self.x)])?;
        let logit = *out.get("logit").and_then(|v| v.first()).ok_or_else(|| anyhow!("the model gave no logit"))?;
        Ok(1.0 / (1.0 + (-logit).exp()))
    }

    /// Whether `pcm16` starts with the name. A failed run counts as not: Pano stays asleep.
    pub fn hears_name(&mut self, pcm16: &[f32]) -> bool {
        self.score(pcm16).is_ok_and(|s| s >= self.threshold)
    }
}

/// The model's input for up to two seconds of sound: each mel band's 198 frames in turn
/// (training/wake model.features); frames past the end of a shorter sound are zeros, each band's
/// average, since the features have it taken off.
fn features(pcm16: &[f32], banks: &[f32], fft: &Fft, x: &mut [f32]) {
    x.fill(0.0);
    let f = voiceprint::fbank(pcm16, banks, fft);
    let n = (f.len() / MELS).min(FRAMES);
    for t in 0..n {
        for m in 0..MELS {
            x[m * FRAMES + t] = f[t * MELS + m];
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// training/wake fixture.py `tone`: 1.5 s of 440 Hz and 880 Hz together.
    fn tone() -> Vec<f32> {
        (0..24_000)
            .map(|i| {
                let t = i as f64 / 16_000.0;
                (0.3 * (2.0 * std::f64::consts::PI * 440.0 * t).sin() + 0.2 * (2.0 * std::f64::consts::PI * 880.0 * t).sin()) as f32
            })
            .collect()
    }

    fn fixture() -> (Vec<u8>, serde_json::Value) {
        let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/wake");
        let bytes = std::fs::read(dir.join("tiny.onnx")).unwrap();
        let want: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(dir.join("tiny.json")).unwrap()).unwrap();
        (bytes, want)
    }

    /// The same features and the same number as the trainer's side (ONNX Runtime), for a
    /// made-up model and a made-up tone (`python -m wake fixture tests/wake` in projord-ai).
    #[test]
    fn matches_the_trainer() {
        let (bytes, want) = fixture();
        let mut m = Model::from_bytes(&bytes).unwrap();
        assert_eq!(m.threshold(), 0.5);
        let mut x = vec![0.0; MELS * FRAMES];
        features(&tone(), &m.banks, &m.fft, &mut x);
        let close = |got: f64, key: &str, tol: f64| {
            let w = want[key].as_f64().unwrap();
            assert!((got - w).abs() <= tol, "{key}: {got} against {w}");
        };
        close(x[0] as f64, "feature_0_0", 1e-3);
        close(x[40 * FRAMES + 100] as f64, "feature_40_100", 1e-3);
        close(x[79 * FRAMES + 197] as f64, "feature_79_197", 0.0);
        close(x.iter().map(|&v| v as f64).sum(), "features_sum", 1e-2);
        let s = m.score(&tone()).unwrap();
        let w = 1.0 / (1.0 + (-want["logit"].as_f64().unwrap()).exp());
        assert!((s as f64 - w).abs() < 1e-4, "{s} against {w}");
        assert_eq!(m.hears_name(&tone()), s >= 0.5);
    }

    #[test]
    fn refuses_a_broken_file() {
        let (bytes, _) = fixture();
        assert!(Model::from_bytes(&bytes[..bytes.len() / 2]).is_err());
        assert!(Model::from_bytes(b"not a model").is_err());
    }

    /// Nothing published yet: the Whisper check runs, and nothing is fetched.
    #[test]
    fn nothing_published_means_whisper() {
        if SHA256.is_empty() && std::env::var("PANORAM_WAKE_MODEL").is_err() {
            assert!(load().is_none());
        }
        assert_eq!(mode(false), Mode::Whisper);
    }

    #[test]
    fn frames_match_the_trainer() {
        assert_eq!(FRAMES, 198);
        assert_eq!(HEAD, (crate::sleep::HEAD_S * 16_000.0) as usize);
    }
}

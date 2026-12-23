//! Pano's own wake-word model (plan part K): hears "Pano" or "Hey Pano" at the start of a stretch
//! of speech, on the processor, in a few milliseconds, where the Whisper name check (sleep.rs)
//! transcribes it. Trained by projord-ai's `training/wake` (its README has the design and the
//! numbers), from the owner's recordings only, with nothing pretrained inside.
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
//! - `Whisper`: today's check alone. Always, while no model is published (no signed `live.json`), when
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
/// A model's SHA-256 fixed at build time, for a model shipped with a release. Empty: the model in
/// use is the one `live.json` names (below), so a better one reaches every copy without a release.
pub const SHA256: &str = "";
/// Projord's public keys for published models (Ed25519), by key id. The private half stays on the
/// owner's PC (projord-ai training/wake/publish.py, `python -m wake key`). Empty until it's made:
/// then no `live.json` is trusted, nothing is downloaded and the Whisper check runs, as today.
const MODEL_KEYS: &[(&str, &str)] = &[("m1", "y9R58fVP5u0nCdp7Y8YVU7zAlA51dmkvGNLt07dT+G0=")];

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

/// The version in use, as `live.json` on the download server says, signed with a key in
/// [`MODEL_KEYS`]. The training side publishes it after a new model beats the one in use on the
/// same held-out recordings (projord-ai training/wake/compare.py).
#[derive(Clone, Debug, PartialEq, serde::Deserialize)]
struct Live {
    version: String,
    file: String,
    sha256: String,
}

/// What a `live.json` signature signs (projord-ai training/wake/publish.py `signed_text` is the same).
fn signed_text(model: &str, doc: &[u8]) -> String {
    use sha2::Digest as _;
    let hash: String = sha2::Sha256::digest(doc).iter().map(|b| format!("{b:02x}")).collect();
    format!("panoram-model-v1|{model}|{hash}")
}

/// `doc` as a [`Live`], if `signature` ("<key id>:<base64>") is one of `keys`' over it and every
/// field is plain: a version of letters, digits and dashes, the file inside that version's folder,
/// and a full SHA-256. None otherwise, and Panoram keeps the model it has.
fn live_from(doc: &[u8], signature: &str, keys: &[(&str, &str)]) -> Option<Live> {
    let (kid, sig) = signature.trim().split_once(':')?;
    if !keys.iter().any(|(id, public)| *id == kid && crate::sign::verify(&signed_text("wake", doc), sig, public)) {
        return None;
    }
    let l: Live = serde_json::from_slice(doc).ok()?;
    let plain = !l.version.is_empty() && l.version.len() <= 32 && l.version.chars().all(|c| c.is_ascii_alphanumeric() || c == '-');
    let sha = l.sha256.len() == 64 && l.sha256.chars().all(|c| c.is_ascii_hexdigit());
    (plain && sha && l.file == format!("{}/{FILE}", l.version)).then_some(l)
}

/// The `live.json` kept here, if it still checks out.
fn live_here() -> Option<Live> {
    let doc = std::fs::read(dir().join("live.json")).ok()?;
    let sig = std::fs::read_to_string(dir().join("live.sig")).ok()?;
    live_from(&doc, &sig, MODEL_KEYS)
}

/// The model file to use and where it comes from: the build's own when [`SHA256`] is set, else the
/// version `live.json` names. None while nothing is published.
fn published() -> Option<(crate::fetch::File, String)> {
    if !SHA256.is_empty() {
        return Some((crate::fetch::File::new(FILE, dir().join(FILE), SHA256), REPO.to_string()));
    }
    let l = live_here()?;
    let to = dir().join(format!("{}-{FILE}", l.version));
    Some((crate::fetch::File::new(FILE, to, &l.sha256), format!("{REPO}/{}", l.version)))
}

/// The model to use, if there is one: PANORAM_WAKE_MODEL names a file to try (a run from the
/// trainer, before it's published); otherwise the published one, once it's downloaded and
/// checked. Pano with another name has none. Looks for a newer version in the background once a
/// run, so the next sleep has it; until a model is here, this one uses Whisper.
pub fn load() -> Option<Model> {
    if crate::name::custom().is_some() {
        return None;
    }
    if let Ok(p) = std::env::var("PANORAM_WAKE_MODEL") {
        return match Model::load(Path::new(&p)) {
            Ok(m) => Some(m),
            Err(e) => {
                eprintln!("wake model {p}: {e:#}");
                None
            }
        };
    }
    if SHA256.is_empty() && MODEL_KEYS.is_empty() {
        return None; // nothing can be published yet: nothing is fetched
    }
    fetch_soon();
    let (f, _) = published()?;
    if !crate::fetch::is_checked(&f) {
        return None;
    }
    match Model::load(&f.to) {
        Ok(m) => Some(m),
        Err(e) => {
            crate::logs::append("note", &format!("Pano's name model didn't load ({e:#}); using the speech model."));
            None
        }
    }
}

/// Reads `live.json` and its signature from the download server and keeps them when they check
/// out and name another version. Ok(false) when there's nothing new.
fn refresh_live() -> Result<bool> {
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .http_status_as_error(false)
        .timeout_global(Some(std::time::Duration::from_secs(30)))
        .build()
        .into();
    let get = |name: &str| -> Result<Option<Vec<u8>>> {
        let url = format!("{REPO}/{name}");
        crate::gate::check(&url)?;
        let mut res = agent.get(url.as_str()).call()?;
        match res.status().as_u16() {
            200 => Ok(Some(res.body_mut().with_config().limit(64 * 1024).read_to_vec()?)),
            404 => Ok(None),
            s => bail!("{name}: the server answered {s}"),
        }
    };
    let (Some(doc), Some(sig)) = (get("live.json")?, get("live.sig")?) else { return Ok(false) };
    let sig = String::from_utf8(sig).context("live.sig")?;
    let Some(new) = live_from(&doc, &sig, MODEL_KEYS) else {
        bail!("live.json isn't signed by Projord; keeping the model here, if any");
    };
    if live_here().as_ref() == Some(&new) {
        return Ok(false);
    }
    let dir = dir();
    std::fs::create_dir_all(&dir)?;
    // Both written whole before either is used: live_here reads only a pair that checks out.
    std::fs::write(dir.join("live.json.part"), &doc)?;
    std::fs::write(dir.join("live.sig.part"), sig.trim())?;
    std::fs::rename(dir.join("live.sig.part"), dir.join("live.sig"))?;
    std::fs::rename(dir.join("live.json.part"), dir.join("live.json"))?;
    Ok(true)
}

/// Looks for a newer version and downloads the model in use if it isn't here, in the background,
/// once per run. An older version's file is removed once the new one is checked.
fn fetch_soon() {
    static STARTED: AtomicBool = AtomicBool::new(false);
    if STARTED.swap(true, Ordering::Relaxed) {
        return;
    }
    let _ = std::thread::Builder::new().name("wake model".into()).spawn(|| {
        if SHA256.is_empty() {
            if let Err(e) = refresh_live() {
                crate::logs::append("note", &format!("Pano's name model: {e:#}"));
            }
        }
        let Some((f, src)) = published() else { return };
        if crate::fetch::is_checked(&f) {
            return;
        }
        let stop = AtomicBool::new(false);
        match crate::fetch::get("Pano's name model", &[src.as_str()], std::slice::from_ref(&f), &stop, &|_| {}) { // gate: fetch::get checks each source
            Ok(()) => remove_old(&f.to),
            Err(e) => crate::logs::append("note", &format!("Pano's name model didn't download ({e:#}); the speech model listens for the name.")),
        }
    });
}

/// Removes other versions' model files beside `keep`.
fn remove_old(keep: &Path) {
    let Ok(entries) = std::fs::read_dir(dir()) else { return };
    for e in entries.flatten() {
        let p = e.path();
        let name = p.file_name().and_then(|n| n.to_str()).unwrap_or_default();
        if p != keep && name.ends_with(&format!("-{FILE}")) {
            let _ = std::fs::remove_file(&p);
        }
    }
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
        let bytes = std::fs::read(path).with_context(|| format!("reading {}", path.display()))?;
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
        if SHA256.is_empty() && MODEL_KEYS.is_empty() && std::env::var("PANORAM_WAKE_MODEL").is_err() {
            assert!(load().is_none());
        }
        assert_eq!(mode(false), Mode::Whisper);
    }

    /// A `live.json` signed by a key made here, as projord-ai's publish.py signs it.
    fn signed(doc: &str) -> (Vec<u8>, String, String) {
        let key = ring::signature::Ed25519KeyPair::from_pkcs8(
            ring::signature::Ed25519KeyPair::generate_pkcs8(&ring::rand::SystemRandom::new()).unwrap().as_ref(),
        )
        .unwrap();
        let public = crate::sign::public_b64(&key);
        let sig = format!("m1:{}", crate::sign::sign(&key, &signed_text("wake", doc.as_bytes())));
        (doc.as_bytes().to_vec(), sig, public)
    }

    const DOC: &str = r#"{"model": "wake", "version": "v2", "file": "v2/wake.onnx", "bytes": 10,
        "sha256": "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef", "threshold": 0.7}"#;

    #[test]
    fn live_json_needs_projords_signature() {
        let (doc, sig, public) = signed(DOC);
        let keys = [("m1", public.as_str())];
        let l = live_from(&doc, &sig, &keys).unwrap();
        assert_eq!((l.version.as_str(), l.file.as_str()), ("v2", "v2/wake.onnx"));
        // Another key, another key id, a changed byte, no signature: refused.
        let (_, _, other) = signed(DOC);
        assert!(live_from(&doc, &sig, &[("m1", other.as_str())]).is_none());
        assert!(live_from(&doc, &sig.replacen("m1", "m2", 1), &keys).is_none());
        let mut changed = doc.clone();
        changed[DOC.find("0.7").unwrap() + 2] = b'1';
        assert!(live_from(&changed, &sig, &keys).is_none());
        assert!(live_from(&doc, "", &keys).is_none());
        assert!(live_from(&doc, &sig, &[]).is_none());
    }

    #[test]
    fn live_json_fields_stay_plain() {
        for bad in [
            DOC.replace(r#""version": "v2", "file": "v2/wake.onnx""#, r#""version": "../x", "file": "../x/wake.onnx""#),
            DOC.replace("v2/wake.onnx", "v3/wake.onnx"),
            DOC.replace("0123456789abcdef0123", "0123"),
        ] {
            let (doc, sig, public) = signed(&bad);
            assert!(live_from(&doc, &sig, &[("m1", public.as_str())]).is_none(), "{bad}");
        }
    }

    #[test]
    fn frames_match_the_trainer() {
        assert_eq!(FRAMES, 198);
        assert_eq!(HEAD, (crate::sleep::HEAD_S * 16_000.0) as usize);
    }
}

//! Pano's setup model (owner, Dec 21, 2026): a small part of Projord AI that ships inside Panoram
//! and runs on this computer, so setup is understood offline and before the terms, with nothing
//! sent anywhere. It's the sorter's kind of model (understand.rs), for all of setup:
//! about 2 MB, read in-process in well under a millisecond per line, with no server and no
//! download. It has one head per setup step, which picks one of the tools that step allows
//! (setup_ai.rs).
//!
//! Its only job is getting the person set up with another AI: Projord's, their own key, or a
//! model on this computer. It never writes what Pano says.
//!
//! It's never trained on what people say, or on any AI service's answers. Projord trains it on
//! lines written by an open model whose licence allows training on them (Apache 2.0;
//! projord-ai/training/setup). Gate's Setup job (projord-ai) releases a version by itself once it
//! passes its checks: the eval test here, at least as good as the version in use on it, and the bar
//! on the owner's labelled setup lines. Its Publish job then commits the file and its SHA-256 here.
//! A version is used only when its SHA-256 is [`RELEASE`]'s;
//! until then setup uses its set phrases and the sorter, as before. `PANORAM_SETUP_MODEL` (a file
//! from projord-ai/training/setup/train.py) runs a candidate for evaluation, and `PANORAM_SETUP_AI=0` turns
//! it off.

use crate::understand::Model;
use sha2::{Digest, Sha256};
use std::sync::OnceLock;

/// The version built into this copy: approved only if [`RELEASE`] names its SHA-256. Built in only
/// with the `setup-model` feature, which is on exactly when a version is approved; otherwise
/// Panoram doesn't carry the 2 MB. Tests always read it.
#[cfg(any(test, feature = "setup-model"))]
static BYTES: &[u8] = include_bytes!(concat!(env!("PANORAM_OWN_MODELS"), "/setup.bin"));
#[cfg(not(any(test, feature = "setup-model")))]
static BYTES: &[u8] = &[];

/// An approved version: its name and the SHA-256 of `assets/setup.bin`.
pub struct Release {
    pub version: &'static str,
    pub sha256: &'static str,
}

/// The approved version, set by Gate's Publish job when a candidate passes the Setup job's checks
/// (projord-ai: gate/pipeline.py `release_check`, steer/publish.py `setup_release`). None would
/// mean no version is approved, so setup runs on the set phrases and the sorter.
/// Setup-1, approved by the owner Dec 23, 2026 (training data: commit 8d791f2).
pub const RELEASE: Option<Release> = Some(Release {
    version: "setup-1",
    sha256: "53bc186f5be051946c5ad756334501f68510e757e7f76c274887d623284c143a",
});

fn sha256(b: &[u8]) -> String {
    crate::fetch::hex(&Sha256::digest(b))
}

/// In tests: whether this build doesn't carry the setup model (own_models.rs `not_built_in`).
#[cfg(test)]
pub fn not_built_in() -> bool {
    crate::own_models::not_built_in(BYTES, "setup.bin")
}

/// The built-in version, whether or not it's approved (for measuring it).
pub fn candidate() -> Option<&'static Model> {
    static M: OnceLock<Option<Model>> = OnceLock::new();
    M.get_or_init(|| Model::parse(BYTES)).as_ref()
}

/// A candidate file named by `PANORAM_SETUP_MODEL`.
fn from_file() -> Option<&'static Model> {
    static M: OnceLock<Option<Model>> = OnceLock::new();
    M.get_or_init(|| {
        let path = std::env::var_os("PANORAM_SETUP_MODEL")?;
        let m = std::fs::read(&path).ok().and_then(|b| Model::parse(&b));
        if m.is_none() {
            crate::logs::append("setup model", &format!("couldn't read {}", std::path::Path::new(&path).display()));
        }
        m
    })
    .as_ref()
}

/// Whether the built-in version is the approved one.
pub fn approved() -> bool {
    static OK: OnceLock<bool> = OnceLock::new();
    *OK.get_or_init(|| match RELEASE {
        Some(r) if r.sha256 == sha256(BYTES) => {
            crate::logs::append("setup model", &format!("using Pano's setup model, version {}", r.version));
            true
        }
        Some(r) => {
            crate::logs::append("setup model", &format!("version {} isn't the file built in; set phrases instead", r.version));
            false
        }
        None => false,
    })
}

/// The setup model to use: a candidate named for evaluation, or the approved version. None when
/// no version is approved (or it's turned off).
pub fn model() -> Option<&'static Model> {
    if std::env::var("PANORAM_SETUP_AI").is_ok_and(|v| v == "0") {
        return None;
    }
    if std::env::var_os("PANORAM_SETUP_MODEL").is_some() {
        return from_file();
    }
    from_update().or_else(|| approved().then(candidate).flatten())
}

/// Whether a setup model has a head for each setup step holding exactly that step's tools.
pub(crate) fn fits(m: &Model) -> bool {
    crate::setup_ai::every_step().iter().all(|step| {
        let allowed = crate::setup_ai::allowed(step);
        m.labels(crate::setup_ai::head(step)).is_some_and(|l| l.len() == allowed.len() && l.iter().zip(&allowed).all(|(a, b)| a == b))
    })
}

/// A newer version from Projord's signed model updates (updates.rs), taken at the start and
/// used only when it loads with a head for each setup step holding exactly that step's tools.
/// Without one, setup uses the version built in, which works offline.
fn from_update() -> Option<&'static Model> {
    static M: OnceLock<Option<Model>> = OnceLock::new();
    M.get_or_init(|| {
        crate::updates::take(&crate::updates::SETUP);
        let path = crate::updates::file(&crate::updates::SETUP, "setup.bin")?;
        let m = crate::own_models::read(&path).ok().and_then(|b| Model::parse(&b)).filter(fits);
        if m.is_none() {
            crate::updates::refuse(&crate::updates::SETUP, &anyhow::anyhow!("setup.bin doesn't have every step's head"));
        } else {
            crate::logs::append("setup model", "using a newer version of Pano's setup model from Projord");
        }
        m
    })
    .as_ref()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The built-in version loads, has a head for each setup step with exactly that step's tools,
    /// and an approval names exactly this file.
    #[test]
    fn built_in_version_loads() {
        if crate::own_models::not_built_in(BYTES, "setup.bin") {
            return;
        }
        let m = candidate().expect("assets/setup.bin didn't load");
        for step in crate::setup_ai::every_step() {
            let head = crate::setup_ai::head(&step);
            let labels = m.labels(head).unwrap_or_else(|| panic!("no {head} head"));
            assert_eq!(labels, crate::setup_ai::allowed(&step), "{head}");
            assert!(labels.iter().all(|l| crate::setup_ai::LABELS.contains(&l.as_str())), "{head}");
        }
        if let Some(r) = RELEASE {
            assert_eq!(r.sha256, sha256(BYTES), "RELEASE names a different file than assets/setup.bin");
        }
        println!("assets/setup.bin: {} bytes, SHA-256 {}", BYTES.len(), sha256(BYTES));
    }

    /// Panoram carries the setup model exactly when a version is approved: the `setup-model`
    /// feature (default features, Cargo.toml) goes on with [`RELEASE`].
    #[test]
    fn built_in_only_when_approved() {
        assert_eq!(cfg!(feature = "setup-model"), RELEASE.is_some(), "turn the setup-model feature on with RELEASE (Cargo.toml default features)");
    }

    /// Panoram's copy gives PyTorch's probabilities: PANORAM_SETUP_REF=<ref.json from
    /// `python train.py out --eval-only out/setup.pt --ref out/ref.json` in projord-ai/training/setup>.
    #[test]
    #[ignore]
    fn matches_pytorch() {
        let path = std::env::var("PANORAM_SETUP_REF").unwrap();
        let rows: Vec<serde_json::Value> = serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap();
        let m = model().or_else(candidate).unwrap();
        let mut worst = 0f32;
        for r in &rows {
            let ours = m.head_scores(r["head"].as_str().unwrap(), r["text"].as_str().unwrap(), None);
            for (i, (_, p)) in ours.iter().enumerate() {
                worst = worst.max((p - r["probs"][i].as_f64().unwrap() as f32).abs());
            }
        }
        println!("{} lines, largest difference {worst}", rows.len());
        assert!(worst < 2e-3);
    }
}

//! What a downloaded widget is: its own manifest (`manifest.json`), and the checks on it.
//!
//! A downloaded widget comes through Panoram's one update path (updates.rs `WIDGETS`): a format 2
//! document signed by Projord's widget-signing key ([`KEYS`]) over `panoram-widget-v2`, listing
//! each of the widget's files (this manifest, the WebAssembly module and its asset pack) with its
//! size and SHA-256. That path refuses anything unsigned, changed, older than what was taken, made
//! for a newer Panoram, revoked or withdrawn, and puts each version in its own folder. Before it
//! starts, Panoram reads this manifest there and uses the widget only when all of these hold:
//! - it's a plain name and a major.minor.patch version, for this Panoram or older;
//! - it asks only for [`INPUTS`] and declares only [`OUTPUTS`], with its alerts well formed;
//! - every file it names is a plain name in its folder with the SHA-256 it gives.
//!
//! The private key never sits on a developer's computer: it's the `widgets-signing` entry in
//! projord-ops, kept in GitHub's secrets, and only the publishing workflow signs
//! (`.github/workflows/widgets-publish.yml`, `scripts/sign-widget.mjs`).

use anyhow::{anyhow, bail, Context, Result};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::path::Path;

/// Projord's widget-signing public keys, by key id (Ed25519, base64). w1 was made on Dec 23, 2026
/// (projord-ops `widgets-signing`; its private half is only in the publish workflow's secret).
pub const KEYS: &[(&str, &str)] = &[("w1", "FHAatZr41to2p+A4ZpELNzklhe0K1pOYRPV+1OzTEbA=")];

/// What Panoram may hand a widget (sandbox.rs calls it with these): `pointer` (mouse or touch while
/// it's focused), `voice` (a line Panoram routed to it), `saved` (what it saved last time),
/// `assets` (its own verified files' bytes).
pub const INPUTS: &[&str] = &["pointer", "voice", "saved", "assets", "data"];
/// What a widget may hand back, each checked by Panoram, which then chooses whether to act:
/// `draw` (shapes in its own rect), `say` (a line), `sound` (one of its own clips by file name),
/// `move` (a game event, kept as data), `save` (its own small state), `schedule` (one of its
/// declared alerts at a time ahead, interruptions.rs; only with Can interrupt allowed). Widgets
/// never call tools, other widgets or anything else of Panoram's: Panoram decides what happens.
pub const OUTPUTS: &[&str] = &["draw", "say", "sound", "move", "save", "schedule"];

/// The manifest, as published.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct Manifest {
    /// Its folder and name: lowercase letters, digits and dashes.
    pub name: String,
    /// major.minor.patch.
    pub version: String,
    /// The oldest Panoram that can run it.
    pub min_panoram: String,
    pub module: FileRef,
    #[serde(default)]
    pub assets: Vec<FileRef>,
    /// What it takes: some of [`INPUTS`].
    #[serde(default)]
    pub inputs: Vec<String>,
    /// What it hands back: some of [`OUTPUTS`].
    #[serde(default)]
    pub outputs: Vec<String>,
    /// Its size in the bubble, in logical pixels at 100% (scaled down to fit, never past the room).
    pub size: [f32; 2],
    /// "Can interrupt" (permissions.rs): the alerts it may raise while Pano is asleep, each with
    /// one of its own sound files. Used only if Projord approved it for this permission too.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub interrupt: Option<Interrupt>,
}

/// A widget's declared alerts for "Can interrupt".
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct Interrupt {
    pub alerts: Vec<AlertSound>,
}

/// One alert: its id and the file (one of its assets) it plays.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct AlertSound {
    pub id: String,
    pub sound: String,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct FileRef {
    pub file: String,
    pub sha256: String,
}

/// A version as three numbers (None when it isn't major.minor.patch).
pub fn version(v: &str) -> Option<(u64, u64, u64)> {
    let mut it = v.trim().split('.').map(|p| p.parse::<u64>().ok());
    let out = (it.next()??, it.next()??, it.next()??);
    it.next().is_none().then_some(out)
}

pub fn sha256_hex(b: &[u8]) -> String {
    Sha256::digest(b).iter().map(|x| format!("{x:02x}")).collect()
}

/// Reads and checks a widget's folder (a version the update path took): its manifest and every
/// file it names. Returns the manifest when it may run on Panoram `panoram`.
pub fn verify(dir: &Path, panoram: &str) -> Result<Manifest> {
    let bytes = std::fs::read(dir.join("manifest.json")).context("no manifest")?;
    let m: Manifest = serde_json::from_slice(&bytes).context("the manifest isn't readable")?;
    if !m.name.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-') || m.name.is_empty() {
        bail!("its name isn't a plain folder name");
    }
    version(&m.version).ok_or_else(|| anyhow!("its version isn't major.minor.patch"))?;
    let need = version(&m.min_panoram).ok_or_else(|| anyhow!("its minimum Panoram version isn't readable"))?;
    if version(panoram).is_some_and(|have| have < need) {
        bail!("{} needs Panoram {} or later", m.name, m.min_panoram);
    }
    for c in &m.inputs {
        if !INPUTS.contains(&c.as_str()) {
            bail!("it asks to be given {c}, which widgets can't have");
        }
    }
    for c in &m.outputs {
        if !OUTPUTS.contains(&c.as_str()) {
            bail!("it declares {c}, which widgets can't hand back");
        }
    }
    if let Some(i) = &m.interrupt {
        if i.alerts.is_empty() || i.alerts.len() > crate::permissions::ALERTS_MAX {
            bail!("it declares {} alerts; 1 to {} are allowed", i.alerts.len(), crate::permissions::ALERTS_MAX);
        }
        for a in &i.alerts {
            if !crate::permissions::alert_id_ok(&a.id) {
                bail!("{:?} isn't an alert id", a.id);
            }
            if !m.assets.iter().any(|f| f.file == a.sound) {
                bail!("alert {} plays {}, which isn't one of its own files", a.id, a.sound);
            }
        }
    }
    if m.outputs.iter().any(|o| o == "schedule") && m.interrupt.is_none() {
        bail!("it declares schedule without any alerts");
    }
    for f in std::iter::once(&m.module).chain(&m.assets) {
        if f.file.contains(['/', '\\']) || f.file.starts_with('.') {
            bail!("{} isn't a plain file name", f.file);
        }
        let b = std::fs::read(dir.join(&f.file)).with_context(|| format!("{} is missing", f.file))?;
        if sha256_hex(&b) != f.sha256.to_lowercase() {
            bail!("{} was changed after it was published", f.file);
        }
    }
    Ok(m)
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// A widget folder as the update path leaves it: the module, one asset and the manifest, in a
    /// version folder (`<item>/1/`), so its saved state goes beside it.
    /// `declares`: inputs and outputs together (each goes where it's known; anything else lands in
    /// the outputs, to be refused).
    pub(crate) fn folder(module: &[u8], version: &str, declares: &[&str]) -> std::path::PathBuf {
        let dir = crate::fetch::tests::temp().join("sketch").join("1");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("w.wasm"), module).unwrap();
        std::fs::write(dir.join("paper.bin"), b"paper").unwrap();
        let m = Manifest {
            name: "sketch".into(),
            version: version.into(),
            min_panoram: "0.1.0".into(),
            module: FileRef { file: "w.wasm".into(), sha256: sha256_hex(module) },
            assets: vec![FileRef { file: "paper.bin".into(), sha256: sha256_hex(b"paper") }],
            inputs: declares.iter().filter(|c| INPUTS.contains(c)).map(|c| c.to_string()).collect(),
            outputs: declares.iter().filter(|c| !INPUTS.contains(c)).map(|c| c.to_string()).collect(),
            size: [280.0, 160.0],
            interrupt: None,
        };
        std::fs::write(dir.join("manifest.json"), serde_json::to_vec(&m).unwrap()).unwrap();
        dir
    }

    #[test]
    fn a_published_widget_is_accepted() {
        let dir = folder(b"\0asm\x01\0\0\0", "1.0.0", &["draw", "say", "pointer"]);
        assert_eq!(verify(&dir, "1.0.0").unwrap().name, "sketch");
    }

    #[test]
    fn a_changed_file_is_refused() {
        let dir = folder(b"\0asm\x01\0\0\0", "1.0.0", &["draw"]);
        std::fs::write(dir.join("w.wasm"), b"\0asm\x01\0\0\0evil").unwrap();
        let e = verify(&dir, "1.0.0").unwrap_err().to_string();
        assert!(e.contains("changed after it was published"), "{e}");
        std::fs::remove_file(dir.join("paper.bin")).unwrap();
        assert!(verify(&dir, "1.0.0").is_err());
    }

    #[test]
    fn a_widget_for_a_newer_panoram_is_refused() {
        let dir = folder(b"\0asm\x01\0\0\0", "1.0.0", &["draw"]);
        let text = std::fs::read_to_string(dir.join("manifest.json")).unwrap().replace("\"0.1.0\"", "\"2.0.0\"");
        std::fs::write(dir.join("manifest.json"), text).unwrap();
        assert!(verify(&dir, "1.9.9").unwrap_err().to_string().contains("needs Panoram 2.0.0"));
        assert!(verify(&dir, "2.0.0").is_ok());
    }

    #[test]
    fn undeclarable_inputs_and_outputs_are_refused() {
        for bad in ["files", "network", "clock", "audio", "tool", "tool:open_page", "widget:other"] {
            let dir = folder(b"\0asm\x01\0\0\0", "1.0.0", &[bad]);
            assert!(verify(&dir, "1.0.0").is_err(), "{bad}");
        }
    }
}

//! What makes a downloaded widget trusted: its manifest, signed by Projord's widget-signing key.
//!
//! A downloaded widget is a folder on Projord's download server: `manifest.json`, its signature
//! `manifest.sig`, the WebAssembly module and its asset pack, each file named in the manifest with
//! its SHA-256. Panoram uses one only when all of these hold, and refuses it otherwise:
//! - the signature checks out with a key Panoram knows ([`KEYS`], by key id, so keys can be
//!   rotated) over the manifest's exact bytes;
//! - every file's SHA-256 is the manifest's (nothing tampered with after signing);
//! - it hasn't expired, and this Panoram is at least the version it needs;
//! - it isn't older than a version of it this computer already accepted (no rollback);
//! - it isn't on Projord's revocation list (itself signed, and never replaced by an older list),
//!   and its key isn't revoked.
//!
//! The private key never sits on a developer's computer: it's the `widgets-signing` entry in
//! projord-ops, kept in GitHub's secrets, and only the publishing workflow signs
//! (`.github/workflows/widgets-publish.yml`, `scripts/sign-widget.mjs`).

use anyhow::{anyhow, bail, Context, Result};
use base64::Engine as _;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::path::Path;

const B64: base64::engine::GeneralPurpose = base64::engine::general_purpose::STANDARD;

/// Projord's widget-signing public keys, by key id (Ed25519, base64). w1 was made on Dec 23, 2026
/// (projord-ops `widgets-signing`; its private half is only in the publish workflow's secret).
pub const KEYS: &[(&str, &str)] = &[("w1", "FHAatZr41to2p+A4ZpELNzklhe0K1pOYRPV+1OzTEbA=")];

/// What Panoram may hand a widget (sandbox.rs calls it with these): `pointer` (mouse or touch while
/// it's focused), `voice` (a line Panoram routed to it), `saved` (what it saved last time),
/// `assets` (its own verified files' bytes).
pub const INPUTS: &[&str] = &["pointer", "voice", "saved", "assets"];
/// What a widget may hand back, each checked by Panoram, which then chooses whether to act:
/// `draw` (shapes in its own rect), `say` (a line), `sound` (one of its own clips by file name),
/// `move` (a game event, kept as data), `save` (its own small state), `schedule` (one of its
/// declared alerts at a time ahead, interruptions.rs; only with Can interrupt allowed). Widgets
/// never call tools, other widgets or anything else of Panoram's: Panoram decides what happens.
pub const OUTPUTS: &[&str] = &["draw", "say", "sound", "move", "save", "schedule"];

/// The manifest, as signed.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct Manifest {
    /// Its folder and name: lowercase letters, digits and dashes.
    pub name: String,
    /// major.minor.patch.
    pub version: String,
    /// The oldest Panoram that can run it.
    pub min_panoram: String,
    /// Seconds since 1970 after which it isn't used (a new signed manifest renews it).
    pub expires: u64,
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

/// `manifest.sig`: which key signed, and the signature over manifest.json's bytes.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Signature {
    pub key_id: String,
    pub sig: String,
}

/// The revocation list (`revoked.json`, signed the same way as a manifest, `revoked.sig`).
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct Revoked {
    /// When it was made (seconds since 1970): an older list never replaces a newer one.
    pub issued: u64,
    /// Widgets revoked: a version, or every version when `version` is empty.
    #[serde(default)]
    pub widgets: Vec<RevokedWidget>,
    /// Signing keys no longer trusted.
    #[serde(default)]
    pub keys: Vec<String>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct RevokedWidget {
    pub name: String,
    #[serde(default)]
    pub version: String,
}

impl Revoked {
    pub fn revokes(&self, m: &Manifest, key_id: &str) -> bool {
        self.keys.iter().any(|k| k == key_id) || self.widgets.iter().any(|w| w.name == m.name && (w.version.is_empty() || w.version == m.version))
    }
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

/// Checks `bytes` was signed by `sig` with one of `keys`; returns the key id.
pub fn check_signature(bytes: &[u8], sig: &Signature, keys: &[(&str, &str)]) -> Result<()> {
    let key = keys.iter().find(|(id, _)| *id == sig.key_id).ok_or_else(|| anyhow!("signed with a key Panoram doesn't know ({})", sig.key_id))?.1;
    let key = B64.decode(key).context("a widget key isn't base64")?;
    let s = B64.decode(sig.sig.trim()).context("the signature isn't base64")?;
    ring::signature::UnparsedPublicKey::new(&ring::signature::ED25519, key).verify(bytes, &s).map_err(|_| anyhow!("the signature doesn't match"))
}

/// What's needed to decide on one widget.
pub struct Trust<'a> {
    pub keys: &'a [(&'a str, &'a str)],
    pub revoked: &'a Revoked,
    /// The newest version of each widget this computer accepted before.
    pub highest: Option<&'a str>,
    /// Seconds since 1970.
    pub now: u64,
    pub panoram: &'a str,
}

/// Reads and checks a widget's folder: the signed manifest and every file it names. Returns the
/// manifest when it may run.
pub fn verify(dir: &Path, t: &Trust) -> Result<Manifest> {
    let bytes = std::fs::read(dir.join("manifest.json")).context("no manifest")?;
    let sig: Signature = serde_json::from_slice(&std::fs::read(dir.join("manifest.sig")).context("not signed")?).context("the signature file isn't readable")?;
    check_signature(&bytes, &sig, t.keys)?;
    let m: Manifest = serde_json::from_slice(&bytes).context("the manifest isn't readable")?;
    if !m.name.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-') || m.name.is_empty() {
        bail!("its name isn't a plain folder name");
    }
    let v = version(&m.version).ok_or_else(|| anyhow!("its version isn't major.minor.patch"))?;
    if t.revoked.revokes(&m, &sig.key_id) {
        bail!("{} {} is revoked", m.name, m.version);
    }
    if m.expires <= t.now {
        bail!("{} {} expired", m.name, m.version);
    }
    let need = version(&m.min_panoram).ok_or_else(|| anyhow!("its minimum Panoram version isn't readable"))?;
    if version(t.panoram).is_some_and(|have| have < need) {
        bail!("{} needs Panoram {} or later", m.name, m.min_panoram);
    }
    if let Some(h) = t.highest.and_then(version) {
        if v < h {
            bail!("{} {} is older than the version already accepted", m.name, m.version);
        }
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
            bail!("{} was changed after it was signed", f.file);
        }
    }
    Ok(m)
}

/// Reads a revocation list and its signature; None when either is missing or doesn't check out.
pub fn read_revoked(list: &[u8], sig: &[u8], keys: &[(&str, &str)]) -> Option<Revoked> {
    let sig: Signature = serde_json::from_slice(sig).ok()?;
    check_signature(list, &sig, keys).ok()?;
    serde_json::from_slice(list).ok()
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use ring::signature::{Ed25519KeyPair, KeyPair};

    pub(crate) struct Signer {
        pub id: &'static str,
        pair: Ed25519KeyPair,
        pub public: &'static str,
    }

    impl Signer {
        pub fn new(id: &'static str) -> Signer {
            let rng = ring::rand::SystemRandom::new();
            let pair = Ed25519KeyPair::from_pkcs8(Ed25519KeyPair::generate_pkcs8(&rng).unwrap().as_ref()).unwrap();
            let public = Box::leak(B64.encode(pair.public_key().as_ref()).into_boxed_str());
            Signer { id, pair, public }
        }

        pub fn sign(&self, bytes: &[u8]) -> Vec<u8> {
            serde_json::to_vec(&Signature { key_id: self.id.into(), sig: B64.encode(self.pair.sign(bytes).as_ref()) }).unwrap()
        }
    }

    /// A widget folder: the module, one asset, the manifest signed by `by`.
    /// `declares`: inputs and outputs together (each goes where it's known; anything else lands in
    /// the outputs, to be refused).
    pub(crate) fn folder(by: &Signer, module: &[u8], version: &str, declares: &[&str]) -> std::path::PathBuf {
        let dir = crate::fetch::tests::temp();
        std::fs::write(dir.join("w.wasm"), module).unwrap();
        std::fs::write(dir.join("paper.bin"), b"paper").unwrap();
        let m = Manifest {
            name: "sketch".into(),
            version: version.into(),
            min_panoram: "0.1.0".into(),
            expires: 4_000_000_000,
            module: FileRef { file: "w.wasm".into(), sha256: sha256_hex(module) },
            assets: vec![FileRef { file: "paper.bin".into(), sha256: sha256_hex(b"paper") }],
            inputs: declares.iter().filter(|c| INPUTS.contains(c)).map(|c| c.to_string()).collect(),
            outputs: declares.iter().filter(|c| !INPUTS.contains(c)).map(|c| c.to_string()).collect(),
            size: [280.0, 160.0],
            interrupt: None,
        };
        let bytes = serde_json::to_vec(&m).unwrap();
        std::fs::write(dir.join("manifest.json"), &bytes).unwrap();
        std::fs::write(dir.join("manifest.sig"), by.sign(&bytes)).unwrap();
        dir
    }

    fn trust<'a>(keys: &'a [(&'a str, &'a str)], revoked: &'a Revoked, highest: Option<&'a str>) -> Trust<'a> {
        Trust { keys, revoked, highest, now: 1_800_000_000, panoram: "1.0.0" }
    }

    #[test]
    fn a_signed_widget_is_accepted() {
        let s = Signer::new("w1");
        let keys = [(s.id, s.public)];
        let dir = folder(&s, b"\0asm\x01\0\0\0", "1.0.0", &["draw", "say", "pointer"]);
        let m = verify(&dir, &trust(&keys, &Revoked::default(), None)).unwrap();
        assert_eq!(m.name, "sketch");
    }

    #[test]
    fn a_tampered_module_is_refused() {
        let s = Signer::new("w1");
        let keys = [(s.id, s.public)];
        let dir = folder(&s, b"\0asm\x01\0\0\0", "1.0.0", &["draw"]);
        std::fs::write(dir.join("w.wasm"), b"\0asm\x01\0\0\0evil").unwrap();
        let e = verify(&dir, &trust(&keys, &Revoked::default(), None)).unwrap_err().to_string();
        assert!(e.contains("changed after it was signed"), "{e}");
        // A manifest edited after signing.
        let dir = folder(&s, b"\0asm\x01\0\0\0", "1.0.0", &["draw"]);
        let edited = std::fs::read_to_string(dir.join("manifest.json")).unwrap().replace("\"draw\"", "\"draw\",\"store\"");
        std::fs::write(dir.join("manifest.json"), edited).unwrap();
        assert!(verify(&dir, &trust(&keys, &Revoked::default(), None)).unwrap_err().to_string().contains("doesn't match"));
        // No signature at all.
        std::fs::remove_file(dir.join("manifest.sig")).unwrap();
        assert!(verify(&dir, &trust(&keys, &Revoked::default(), None)).is_err());
    }

    #[test]
    fn a_wrong_key_is_refused() {
        let (ours, theirs) = (Signer::new("w1"), Signer::new("w1"));
        let keys = [(ours.id, ours.public)];
        let dir = folder(&theirs, b"\0asm\x01\0\0\0", "1.0.0", &["draw"]);
        assert!(verify(&dir, &trust(&keys, &Revoked::default(), None)).unwrap_err().to_string().contains("doesn't match"));
        let other = Signer::new("w9");
        let dir = folder(&other, b"\0asm\x01\0\0\0", "1.0.0", &["draw"]);
        assert!(verify(&dir, &trust(&keys, &Revoked::default(), None)).unwrap_err().to_string().contains("doesn't know"));
        // A key the real list doesn't hold is refused there too.
        assert!(verify(&dir, &trust(KEYS, &Revoked::default(), None)).is_err());
    }

    #[test]
    fn a_downgrade_is_refused() {
        let s = Signer::new("w1");
        let keys = [(s.id, s.public)];
        let dir = folder(&s, b"\0asm\x01\0\0\0", "1.2.0", &["draw"]);
        assert!(verify(&dir, &trust(&keys, &Revoked::default(), Some("1.3.0"))).unwrap_err().to_string().contains("older"));
        assert!(verify(&dir, &trust(&keys, &Revoked::default(), Some("1.2.0"))).is_ok());
    }

    #[test]
    fn revoked_and_expired_are_refused() {
        let s = Signer::new("w1");
        let keys = [(s.id, s.public)];
        let dir = folder(&s, b"\0asm\x01\0\0\0", "1.0.0", &["draw"]);
        let list = Revoked { issued: 5, widgets: vec![RevokedWidget { name: "sketch".into(), version: "1.0.0".into() }], keys: vec![] };
        assert!(verify(&dir, &trust(&keys, &list, None)).unwrap_err().to_string().contains("revoked"));
        let list = Revoked { issued: 5, widgets: vec![], keys: vec!["w1".into()] };
        assert!(verify(&dir, &trust(&keys, &list, None)).is_err(), "a revoked key");
        let none = Revoked::default();
        let mut t = trust(&keys, &none, None);
        t.now = 4_000_000_001;
        assert!(verify(&dir, &t).unwrap_err().to_string().contains("expired"));
        // The list itself must be signed.
        let bytes = serde_json::to_vec(&Revoked { issued: 9, ..Default::default() }).unwrap();
        assert!(read_revoked(&bytes, &s.sign(&bytes), &keys).is_some());
        assert!(read_revoked(&bytes, &Signer::new("w1").sign(&bytes), &keys).is_none());
    }

    #[test]
    fn undeclarable_inputs_and_outputs_are_refused() {
        let s = Signer::new("w1");
        let keys = [(s.id, s.public)];
        for bad in ["files", "network", "clock", "audio", "tool", "tool:open_page", "widget:other"] {
            let dir = folder(&s, b"\0asm\x01\0\0\0", "1.0.0", &[bad]);
            assert!(verify(&dir, &trust(&keys, &Revoked::default(), None)).is_err(), "{bad}");
        }
    }

    /// A folder signed by scripts/sign-widget.mjs (testdata/signed, with a test-only key: 32 bytes
    /// of 7) passes, so the script and this check agree on the format. To remake it, run the
    /// script's `sign --key-id test` on that folder with that key.
    #[test]
    fn the_signing_scripts_output_is_accepted() {
        let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src/widgets/addon/testdata/signed");
        let keys = [("test", "6kpsY+KcUgq+9VB7Ey7F+ZVHdq6+vnuSQh7qaRRG0iw=")];
        let m = verify(&dir, &trust(&keys, &Revoked::default(), None)).unwrap();
        assert_eq!((m.name.as_str(), m.outputs.len()), ("fixture", 2));
        assert!(verify(&dir, &trust(&[("test", "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA=")], &Revoked::default(), None)).is_err());
    }
}

//! Panoram's one update path for everything signed that changes without a Panoram release: better
//! trained versions of the models that run on this computer, game skills (one per program) and
//! downloaded widgets. The app itself updates through updater.rs.
//!
//! **Groups.** Each group has its own keys and its own signing domain, so a signature for one group
//! never passes for another, and one leaked key can't push everything ([`Group`]): models
//! ([`MODELS`], format 1, at the address below, which older copies of Panoram read), skills
//! ([`SKILLS`], format 2, `https://builds.projord.com/updates/skills/<program>.json`) and widgets
//! ([`WIDGETS`], format 2, `.../updates/widgets/<name>.json`, kept in their item folder). A group's items
//! are fixed ([`KINDS`]) or named when first asked for ([`named`]); a named item is checked again on
//! every event once this computer has it. Format 2 adds `revoked` (serials refused from then on,
//! kept per item) and `withdrawn` (no files: the item here is removed); its manifest names the item
//! in `name` where format 1 says `model`.
//!
//! Each model has one signed manifest on Projord's download server,
//! `https://builds.projord.com/models/updates/<model>.json`:
//!
//! ```text
//! { "manifest": "<the manifest's exact text>", "signature": "<key id>:<base64 Ed25519>" }
//! ```
//!
//! The manifest's text is JSON: `format` (1), `model`, `version` (a whole number, higher is newer),
//! `serial` (a whole number that grows with every manifest for that model, forward or back),
//! `rollback`, `min_panoram` (the oldest Panoram it works with), `files` (each one's `name`, `size`
//! and `sha256`) and `scores` (its card's grades, shown, never acted on). The signature covers
//! `"panoram-model-v1\n"` followed by that exact text, made with Projord's model key
//! (projord-ai/training/sign_model.mjs, on the owner's computer; docs/keys.md). It's neither the
//! update key (updater.rs) nor the skill key (skill.rs). Game skills keep their own signed path
//! (skill.rs) beside this one until projord-game's models move here.
//!
//! What Panoram takes ([`accept`]):
//! - only a manifest whose signature checks out with a key in [`MODEL_KEYS`];
//! - only one made for this Panoram or older: a `min_panoram` newer than this copy is refused;
//! - only a serial above the last one taken, so an old signed manifest can't be played again;
//! - only a version newer than the one in use, unless the manifest says it's a rollback (version 0,
//!   or any version up to the one shipped, means the version shipped with the app);
//! - files only over HTTPS from builds.projord.com, with no redirects, each its signed size and
//!   SHA-256, and only the file names that model reads ([`Kind::files`]).
//!
//! When: the same events as app updates (Panoram starts, Pano goes to sleep, the computer is
//! locked or unlocked), at most once an hour after the first; never a timer. The check and the
//! download run on one low-priority thread.
//!
//! A version that arrives waits as "ready" until the model's own safe point, where its code calls
//! [`take`]: between utterances for hearing, between replies for the voice, the next sleep for the
//! wake word, the next use for the name sounds, and the next start for the rest. Without a version
//! of its own, each model uses the one shipped with the app, which is also what setup uses offline.
//!
//! **projord-game comes first.** While Panoram plays a game (`neural::awake::playing`) nothing here
//! runs: no check, no download (one under way stops at its next block), no signature work and no
//! swap. The play loop never calls into this module, so it never waits on it.

use anyhow::{anyhow, bail, Context, Result};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;
use std::time::{Duration, Instant};

thread_local! {
    /// The download someone waits for on this thread (the game model, asked for by autoplay):
    /// what it's called, and its place in the progress widget once a file downloads.
    static SHOWN: std::cell::RefCell<Option<(&'static str, Option<crate::transfers::Transfer>)>> = const { std::cell::RefCell::new(None) };
}

/// Counts `n` more bytes to download (`total`) or come (else) on this thread's shown download.
fn shown_add(n: u64, total: bool) {
    SHOWN.with_borrow_mut(|s| {
        let Some((what, t)) = s.as_mut() else { return };
        let t = t.get_or_insert_with(|| crate::transfers::start(what));
        if total {
            t.add_total(n);
        } else {
            t.add(n);
        }
    });
}

/// Projord's model keys: (key id, Ed25519 public key in base64). A manifest signed by any of them
/// is trusted. `m2` is the owner's, kept offline and used by hand (sign_model.mjs); `g1` is Gate's
/// own, sealed on the owner's PC, used when the owner taps Approve on Gate's page or, with Gate's
/// signing switch on, for a version that passed its safety check (projord-ai gate/auto_sign.py).
/// `c1` is Gate's cloud signer's: a key in Google Cloud KMS that can't be exported, used only by
/// Gate's signing function on Modal, for the owner's Approve and automatic signing while the
/// owner's PC is off (projord-ai gate/cloud_sign.py). Removing a key here in a release revokes it
/// (docs/keys.md).
pub const MODEL_KEYS: &[(&str, &str)] = &[
    ("m2", "qjKauob4dbXCk1GUeIRkom0HoFIW6zgWOM50Y09I8i8="),
    ("g1", "frMMn/iotniD7lK/KMIaqByNxQZnMfEbkkxl+oTqCC4="),
    ("c1", "d0t9PoUKz7UDHU9jZ7bXdauU1XYGCpGV1UNY3WIBGGg="),
];

/// Key ids never trusted, whatever MODEL_KEYS says: `m1` was an old unsealed key the wake word's
/// trainer kept on disk (Dec 26, 2026).
const RETIRED_KEYS: &[&str] = &["m1"];

/// Where the manifests and files are. Nothing else is ever contacted.
const HOST: &str = "builds.projord.com";
const BASE: &str = "https://builds.projord.com/models/updates";
/// What a model signature covers, before the manifest's text: keeps a model signature from passing
/// for any other kind of signature.
const DOMAIN: &str = "panoram-model-v1\n";

/// A group of signed items, with its own keys and signing domain.
#[derive(Debug, PartialEq)]
pub struct Group {
    pub name: &'static str,
    /// What its signatures cover before the manifest's text.
    pub domain: &'static str,
    pub keys: &'static [(&'static str, &'static str)],
    /// Where its documents are: `<base>/<item>.json`, and files at `<base>/<item>/<version>/<file>`.
    pub base: &'static str,
    /// The manifest format its documents use.
    pub format: u32,
    /// For a named item ([`named`]): the files it may list, its largest file, and where it changes over.
    pub item_files: Files,
    pub item_max: u64,
    pub item_swaps: &'static str,
    /// Where its items' folders are, when not in this store's own folder (widgets keep theirs in
    /// their item folder, items.rs, so removing the item removes every version).
    pub home: Option<fn() -> PathBuf>,
}

/// The models that run on this computer (format 1, kept for the copies of Panoram that read it).
pub const MODELS: Group = Group {
    name: "models",
    domain: DOMAIN,
    keys: MODEL_KEYS,
    base: BASE, // gate: an address; Server::get checks each request
    format: 1,
    item_files: Files::Only(&[]),
    item_max: 0,
    item_swaps: "",
    home: None,
};

/// Game skills, one per program (skill.rs), signed with the offline skill key
/// (projord-ai/training/sign_skill.mjs).
pub const SKILLS: Group = Group {
    name: "skills",
    domain: "panoram-skill-v2\n",
    keys: crate::skill::SKILL_KEYS,
    base: "https://builds.projord.com/updates/skills", // gate: an address; Server::get checks each request
    format: 2,
    item_files: Files::Only(&["model.bin"]),
    item_max: 512 * MB,
    item_swaps: "when play next starts",
    home: None,
};

/// Downloaded widgets (widgets/addon), signed only by the publish workflow's key (w1,
/// scripts/sign-widget.mjs). Each lists its own manifest.json, module and assets by name.
pub const WIDGETS: Group = Group {
    name: "widgets",
    domain: "panoram-widget-v2\n",
    keys: crate::widgets::addon::manifest::KEYS,
    base: "https://builds.projord.com/updates/widgets", // gate: an address; Server::get checks each request
    format: 2,
    item_files: Files::Plain(64),
    item_max: 64 * MB,
    item_swaps: "when it next opens",
    home: Some(widgets_home),
};

fn widgets_home() -> PathBuf {
    crate::config::app_dir().join("widgets")
}

/// Projord's data-signing keys: (key id, Ed25519 public key in base64), for the packs of what
/// Panoram shows, says and plays (packs.rs). Made by projord-ops (npm run keys:apply -- --only
/// data-signing), whose private half is only in GitHub's PROJORD_DATA_SIGNING_KEY; signed in CI on
/// main (.github/workflows/packs-publish.yml).
pub const DATA_KEYS: &[(&str, &str)] = &[("d1", "kv7plLOMkPW/JzVfAfcZ7bG9H17gxiIK/I5onNHeY2E=")];

/// Packs of data that change without a release: each language's lines, the looks and the sounds
/// (packs.rs), signed with [`DATA_KEYS`].
pub const DATA: Group = Group {
    name: "data",
    domain: "panoram-data-v2\n",
    keys: DATA_KEYS,
    base: "https://builds.projord.com/updates/data", // gate: an address; Server::get checks each request
    format: 2,
    item_files: Files::Plain(64),
    item_max: 32 * MB,
    item_swaps: "at once",
    home: None,
};

/// Every group whose items can be named.
const NAMED_GROUPS: &[&Group] = &[&SKILLS, &WIDGETS, &DATA];

/// The files an item may list.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Files {
    /// Only these names, each at most once.
    Only(&'static [&'static str]),
    /// Any plain file names (no folders, not hidden), at most this many.
    Plain(usize),
}

impl Files {
    fn allows(&self, name: &str, count: usize) -> bool {
        match self {
            Files::Only(list) => list.contains(&name),
            Files::Plain(max) => count <= *max && plain_name(name),
        }
    }
}

/// A name that is one plain file or folder: lowercase letters, digits, dots, dashes and
/// underscores, not starting with a dot, at most 64 characters.
fn plain_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 64
        && !name.starts_with('.')
        && name.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || matches!(b, b'.' | b'-' | b'_'))
}
/// The least time between checks after the first, however often the events that ask come.
const RECHECK: Duration = Duration::from_secs(60 * 60);
/// The largest manifest document read.
const DOC_LIMIT: u64 = 64 * 1024;

/// An item that can be updated this way: one of [`KINDS`], or a named one ([`named`]).
#[derive(Debug, PartialEq)]
pub struct Kind {
    pub group: &'static Group,
    /// Its name in the manifest and on the server.
    pub name: std::borrow::Cow<'static, str>,
    /// The version shipped with the app: a version at or below it is the shipped one.
    pub shipped: u64,
    /// The file names it reads; a manifest lists only these.
    pub files: Files,
    /// The largest file accepted.
    pub max_bytes: u64,
    /// Where it changes over, in words (for the docs and the log).
    pub swaps: &'static str,
    /// One of Projord's own models, locked on this computer once it's checked (own_models.rs) and
    /// read through it. Off for the models whose loaders read a folder of files themselves
    /// (hearing, voice, voice print; none published yet) and for data that isn't a model.
    pub locked: bool,
}

const MB: u64 = 1024 * 1024;

const fn model(name: &'static str, shipped: u64, files: &'static [&'static str], max_bytes: u64, swaps: &'static str) -> Kind {
    Kind { group: &MODELS, name: std::borrow::Cow::Borrowed(name), shipped, files: Files::Only(files), max_bytes, swaps, locked: true }
}

/// [`model`], kept as it came on this computer.
const fn open_model(name: &'static str, shipped: u64, files: &'static [&'static str], max_bytes: u64, swaps: &'static str) -> Kind {
    Kind { group: &MODELS, name: std::borrow::Cow::Borrowed(name), shipped, files: Files::Only(files), max_bytes, swaps, locked: false }
}

/// The item called `name` in `group`: a plain name (lowercase letters, digits and dashes), else None.
pub fn named(group: &'static Group, name: &str) -> Option<Kind> {
    if !plain_name(name) || name.contains(['.', '_']) {
        return None;
    }
    Some(Kind { group, name: name.to_string().into(), shipped: 0, files: group.item_files, max_bytes: group.item_max, swaps: group.item_swaps, locked: false })
}

impl Kind {
    /// Its key in the store and its folder there: the name for models (as before), `<group>/<name>`
    /// for the rest.
    fn key(&self) -> String {
        if self.group.name == MODELS.name {
            self.name.to_string()
        } else {
            format!("{}/{}", self.group.name, self.name)
        }
    }
}

pub const HEARING: Kind = open_model("hearing", 0, &["config.json", "tokenizer.json", "model-q.safetensors"], 600 * MB, "between utterances");
pub const VOICE: Kind = open_model("voice", 0, &["kokoro.safetensors"], 600 * MB, "between replies");
pub const VOICEPRINT: Kind = open_model(
    "voiceprint",
    0,
    &["voiceprint.onnx"],
    200 * MB,
    "between utterances, only while no voice print is made (a print is the model's own numbers)",
);
pub const NAME_SOUNDS: Kind = model("name-sounds", 0, &["zipa-small.onnx"], 300 * MB, "at its next use");
pub const WAKE: Kind = model("wake", 0, &["wake.onnx"], 100 * MB, "at the next sleep");
pub const ROUTER: Kind = model("router", 0, &["model.gguf"], 2048 * MB, "at the next start");
/// The setup model: setup-1 ships inside Panoram (setup_model.rs).
pub const SETUP: Kind = model("setup", 1, &["setup.bin"], 50 * MB, "at the next start");
/// The router on the computer (local_router.rs): not built into Panoram, only downloaded this way.
pub const LOCAL_ROUTER: Kind = model("local-router", 0, &["local-router.bin"], 50 * MB, "at the next start");

/// projord-game, the fast model that plays any game (game.rs): none ships with the app (Panoram
/// stays small), so it arrives on first use and is checked only once someone has asked Pano to
/// play ([`wanted`]). Never during a game: a new version goes into use when play next starts.
pub const PROJORD_GAME: Kind = model("projord-game", 0, &["model.bin"], 200 * MB, "when play next starts");

/// Every model on this path.
/// projord-game's gap filler (game.rs `Filler`): a tiny network on the processor, fetched with
/// projord-game and taken with it when play next starts.
pub const PROJORD_GAME_FILLER: Kind = model("projord-game-filler", 0, &["filler.bin"], 10 * MB, "when play next starts");

/// The starting pauses every new person's waits start from (turn_wait.rs), rebuilt from Training
/// Program members' pause counts by Gate's "Starting pauses" card: numbers only, no model.
pub const TURN_WAIT: Kind = open_model("turn-wait", 0, &["pauses-start.json"], MB, "at the next start");

/// The maths reader (maths_reader/): none ships inside the app; the version fetched on its first
/// use (maths-reader-1, its hashes in maths_reader/mod.rs) is the shipped one. Checked only once this computer has
/// it ([`here`]), so nobody downloads it unasked. A version lists the files it changes; the rest
/// come from the fetched one.
pub const MATHS_READER: Kind = open_model("maths-reader", 1, &["maths-reader.safetensors", "tokenizer.json", "LICENSE"], 200 * MB, "at its next use");

pub const KINDS: &[&Kind] = &[&HEARING, &VOICE, &VOICEPRINT, &NAME_SOUNDS, &WAKE, &ROUTER, &SETUP, &LOCAL_ROUTER, &PROJORD_GAME, &PROJORD_GAME_FILLER, &TURN_WAIT, &MATHS_READER];

/// Whether two kinds are the same item, by group and name: a const has no single address, so
/// pointers can't tell kinds apart.
fn same(a: &Kind, b: &Kind) -> bool {
    a.group.name == b.group.name && a.name == b.name
}

/// Whether this computer has `kind` in some version, so checking it downloads nothing unasked: the
/// models fetched on first use (projord-game once someone asked Pano to play, the maths reader once
/// it was fetched); every other model is always checked.
fn here(kind: &Kind) -> bool {
    if same(kind, &PROJORD_GAME) || same(kind, &PROJORD_GAME_FILLER) {
        return wanted();
    }
    if same(kind, &MATHS_READER) {
        return !cfg!(test) && crate::maths_reader::dir().join(crate::maths_reader::WEIGHTS).exists();
    }
    true
}

/// One file of a version.
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
pub struct FileEntry {
    pub name: String,
    pub size: u64,
    pub sha256: String,
}

/// A manifest's text, read.
#[derive(Clone, Debug, Deserialize, PartialEq)]
pub struct Manifest {
    pub format: u32,
    /// The item: `name` in format 2, `model` in format 1.
    #[serde(alias = "model")]
    pub name: String,
    pub version: u64,
    pub serial: u64,
    #[serde(default)]
    pub rollback: bool,
    pub min_panoram: String,
    #[serde(default)]
    pub files: Vec<FileEntry>,
    #[serde(default)]
    pub scores: serde_json::Value,
    /// Format 2: serials of this item never used again.
    #[serde(default)]
    pub revoked: Vec<u64>,
    /// Format 2: no files; the item here is removed.
    #[serde(default)]
    pub withdrawn: bool,
}

/// The document on the server.
#[derive(Deserialize)]
struct Doc {
    manifest: String,
    signature: String,
}

/// A version on this computer.
#[derive(Clone, Debug, Default, Deserialize, Serialize, PartialEq)]
pub struct Version {
    pub version: u64,
    pub files: Vec<FileEntry>,
    /// The serial it came with (0 before serials were kept per version).
    #[serde(default)]
    pub serial: u64,
}

/// What this computer has for one model.
#[derive(Clone, Debug, Default, Deserialize, Serialize, PartialEq)]
struct Entry {
    /// The last serial taken.
    serial: u64,
    /// In use: None is the version shipped with the app.
    active: Option<Version>,
    /// Downloaded and checked, waiting for the model's safe point. A version with no files means
    /// "back to the shipped one".
    ready: Option<Version>,
    /// Serials never used again (format 2), at most [`MAX_REVOKED`].
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    revoked: Vec<u64>,
    /// Projord withdrew it (format 2): nothing of it runs until a newer signed version comes.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    withdrawn: bool,
}

/// The most revoked serials kept for one item.
const MAX_REVOKED: usize = 1000;

/// `a` and `b`'s serials together, sorted, the newest [`MAX_REVOKED`].
fn merged(a: &[u64], b: &[u64]) -> Vec<u64> {
    let mut all: Vec<u64> = a.iter().chain(b).copied().collect();
    all.sort_unstable();
    all.dedup();
    if all.len() > MAX_REVOKED {
        all.drain(..all.len() - MAX_REVOKED);
    }
    all
}

/// What a manifest asks for, once it's accepted.
#[derive(Debug, PartialEq)]
pub enum Plan {
    /// Download this version and make it ready.
    Get(Manifest),
    /// Go back to the version shipped with the app.
    Shipped(u64),
    /// Remove the item here (format 2's `withdrawn`).
    Withdraw(Manifest),
}

/// The text a model manifest's signature covers.
#[cfg(test)]
pub fn signed_bytes(manifest_text: &str) -> Vec<u8> {
    signed_bytes_in(DOMAIN, manifest_text)
}

/// The text a manifest's signature covers in a group with this domain.
pub fn signed_bytes_in(domain: &str, manifest_text: &str) -> Vec<u8> {
    [domain.as_bytes(), manifest_text.as_bytes()].concat()
}

/// Whether `signature` ("<key id>:<base64>") is one of `keys`' signature of `manifest_text` in
/// the group with this `domain`.
fn signed_with(domain: &str, keys: &[(&str, &str)], manifest_text: &str, signature: &str) -> bool {
    use base64::Engine as _;
    let Some((kid, sig)) = signature.trim().split_once(':') else { return false };
    if RETIRED_KEYS.contains(&kid) {
        return false;
    }
    let Ok(sig) = base64::engine::general_purpose::STANDARD.decode(sig) else { return false };
    keys.iter().any(|(id, public)| {
        *id == kid
            && base64::engine::general_purpose::STANDARD
                .decode(public)
                .is_ok_and(|key| crate::sign::verify_bytes(&signed_bytes_in(domain, manifest_text), &sig, &key))
    })
}

fn is_sha256(s: &str) -> bool {
    s.len() == 64 && s.bytes().all(|b| b.is_ascii_hexdigit())
}

/// Reads and checks a manifest document for `kind`, against what this computer has (`entry`) and
/// this Panoram's version (`panoram`). Err says why it's refused.
fn accept(doc: &[u8], keys: &[(&str, &str)], kind: &Kind, entry: &Entry, panoram: &str) -> Result<Plan> {
    let doc: Doc = serde_json::from_slice(doc).context("not a manifest document")?;
    if !signed_with(kind.group.domain, keys, &doc.manifest, &doc.signature) {
        bail!("the signature doesn't check out with Projord's {} keys", kind.group.name);
    }
    let m: Manifest = serde_json::from_str(&doc.manifest).context("the signed manifest isn't readable")?;
    if m.format != kind.group.format {
        bail!("manifest format {} is for another Panoram", m.format);
    }
    if m.name != kind.name {
        bail!("it's the manifest for {}, not {}", m.name, kind.name);
    }
    if crate::updater::is_newer(&m.min_panoram, panoram) {
        bail!("version {} needs Panoram {} or later", m.version, m.min_panoram);
    }
    if m.serial <= entry.serial {
        bail!("serial {} isn't newer than {} (taken already)", m.serial, entry.serial);
    }
    if entry.revoked.contains(&m.serial) || m.revoked.contains(&m.serial) {
        bail!("serial {} was revoked", m.serial);
    }
    if m.format == 1 && (m.withdrawn || !m.revoked.is_empty()) {
        bail!("a model goes back with a rollback, not a withdrawal");
    }
    if m.withdrawn {
        if !m.files.is_empty() {
            bail!("a withdrawal lists no files");
        }
        return Ok(Plan::Withdraw(m));
    }
    let have = entry.ready.as_ref().or(entry.active.as_ref()).map_or(kind.shipped, |v| v.version.max(kind.shipped));
    if m.rollback && m.version <= kind.shipped {
        return Ok(Plan::Shipped(m.serial));
    }
    if !m.rollback && m.version <= have {
        bail!("version {} isn't newer than {have}", m.version);
    }
    if m.rollback && m.version >= have {
        bail!("a rollback to {} isn't older than {have}", m.version);
    }
    if m.files.is_empty() {
        bail!("version {} lists no files", m.version);
    }
    let mut seen = vec![];
    for f in &m.files {
        if !kind.files.allows(&f.name, m.files.len()) || seen.contains(&&f.name) {
            bail!("{} isn't a file {} reads", f.name, kind.name);
        }
        if !is_sha256(&f.sha256) || f.size == 0 || f.size > kind.max_bytes {
            bail!("{} has no proper size or SHA-256", f.name);
        }
        seen.push(&f.name);
    }
    Ok(Plan::Get(m))
}

/// Where a model's files come from: Projord's server, or a stand-in in tests.
pub trait Source {
    /// The model's manifest document; Ok(None) when there's none.
    fn doc(&self, kind: &Kind) -> Result<Option<Vec<u8>>>;
    /// One file of a version, read into `to` in blocks; `go` is asked before each block and a
    /// false stops it.
    fn file(&self, kind: &Kind, version: u64, name: &str, limit: u64, to: &mut dyn Write, go: &dyn Fn() -> bool) -> Result<()>;
}

/// The accounts service, whose signed links (own_models.rs) serve Projord's own model files under
/// /models/.
const LINK_HOST: &str = "accounts.projord.com";

/// Ok when `url` is HTTPS on [`HOST`] (or a signed link's /models/ on [`LINK_HOST`]), on the usual
/// port, with no user name.
fn allowed(url: &str) -> Result<()> {
    let uri: ureq::http::Uri = url.parse().with_context(|| format!("not an address: {url}"))?;
    let authority = uri.authority().ok_or_else(|| anyhow!("no host in {url}"))?;
    if uri.scheme_str() != Some("https") || authority.as_str().contains('@') || authority.port_u16().is_some_and(|p| p != 443) {
        bail!("{url} isn't a plain HTTPS address");
    }
    let link = authority.host().eq_ignore_ascii_case(LINK_HOST) && uri.path().starts_with("/models/");
    if !authority.host().eq_ignore_ascii_case(HOST) && !link {
        bail!("{} isn't Projord's download host", authority.host());
    }
    Ok(())
}

/// Projord's download server, with no redirects followed.
struct Server(ureq::Agent);

impl Server {
    fn new() -> Server {
        Server(
            ureq::Agent::config_builder()
                .timeout_connect(Some(Duration::from_secs(15)))
                .timeout_recv_response(Some(Duration::from_secs(30)))
                .max_redirects(0)
                .http_status_as_error(false)
                .build()
                .into(),
        )
    }

    fn get(&self, url: &str) -> Result<Option<ureq::http::Response<ureq::Body>>> {
        allowed(url)?;
        crate::gate::check(url)?;
        let res = self.0.get(url).header("User-Agent", "Panoram-models").call().with_context(|| url.to_string())?;
        match res.status().as_u16() {
            200 => Ok(Some(res)),
            404 => Ok(None),
            s => bail!("{url} answered {s}"),
        }
    }
}

impl Source for Server {
    fn doc(&self, kind: &Kind) -> Result<Option<Vec<u8>>> {
        let Some(mut res) = self.get(&format!("{}/{}.json", kind.group.base, kind.name))? else { return Ok(None) }; // gate: Server::get checks it
        Ok(Some(res.body_mut().with_config().limit(DOC_LIMIT).read_to_vec()?))
    }

    fn file(&self, kind: &Kind, version: u64, name: &str, limit: u64, to: &mut dyn Write, go: &dyn Fn() -> bool) -> Result<()> {
        let path = format!("{}/{version}/{name}", kind.name);
        // Projord's own models come through a link signed for this account first (own_models.rs).
        let mut signed = None;
        if kind.group.name == MODELS.name {
            if let Some(base) = crate::own_models::signed("updates") {
                let url = format!("{base}/{path}"); // gate: Server::get checks it
                match self.get(&url) {
                    Ok(r) => signed = r,
                    Err(e) => log(&format!("{}: the signed link failed ({e:#})", kind.name)),
                }
            }
        }
        let url = format!("{}/{path}", kind.group.base); // gate: Server::get checks it
        let mut res = match signed {
            Some(r) => r,
            None if crate::own_models::PUBLIC_TOO || kind.group.name != MODELS.name => self.get(&url)?.ok_or_else(|| anyhow!("{url} isn't there"))?,
            None => bail!("{} version {version} isn't available through this account", kind.name),
        };
        let mut body = res.body_mut().with_config().limit(limit + 1).reader();
        let mut buf = vec![0u8; 256 * 1024];
        loop {
            if !go() {
                bail!(Paused);
            }
            let n = body.read(&mut buf)?;
            if n == 0 {
                return Ok(());
            }
            to.write_all(&buf[..n])?;
        }
    }
}

/// A download stopped because a game started; it carries on at the next check.
#[derive(Debug)]
struct Paused;

impl std::fmt::Display for Paused {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("stopped for a game")
    }
}

/// This computer's model versions: the files under `root` and `state.json` there.
pub struct Store {
    root: PathBuf,
    /// Whether a game is being played (never this module's business to wait on).
    playing: fn() -> bool,
    state: Mutex<BTreeMap<String, Entry>>,
}

impl Store {
    pub fn open(root: PathBuf, playing: fn() -> bool) -> Store {
        let state = std::fs::read(root.join("state.json")).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default();
        Store { root, playing, state: Mutex::new(state) }
    }

    fn entry(&self, kind: &Kind) -> Entry {
        self.state.lock().map(|s| s.get(&kind.key()).cloned().unwrap_or_default()).unwrap_or_default()
    }

    /// Whether this computer has a record of `kind` at all.
    fn knows(&self, kind: &Kind) -> bool {
        self.state.lock().is_ok_and(|s| s.contains_key(&kind.key()))
    }

    /// The named items this computer has a version of in use, on disk. One whose folder went
    /// (its item was removed) isn't checked, so nothing comes back by itself.
    fn named_here(&self) -> Vec<Kind> {
        let keys: Vec<String> = match self.state.lock() {
            Ok(s) => s.keys().filter(|k| k.contains('/')).cloned().collect(),
            Err(_) => return vec![],
        };
        keys.iter()
            .filter_map(|k| {
                let (g, name) = k.split_once('/')?;
                let group = NAMED_GROUPS.iter().find(|x| x.name == g)?;
                named(group, name)
            })
            .filter(|kind| self.active(kind).is_some())
            .collect()
    }

    fn save(&self, kind: &Kind, e: Entry) -> Result<()> {
        let mut s = self.state.lock().map_err(|_| anyhow!("state lock"))?;
        s.insert(kind.key(), e);
        self.write(&s)
    }

    /// Drops this computer's record of `kind` (its item was removed; its folder went with it).
    fn forget(&self, kind: &Kind) -> Result<()> {
        let mut s = self.state.lock().map_err(|_| anyhow!("state lock"))?;
        if s.remove(&kind.key()).is_some() {
            self.write(&s)?;
        }
        Ok(())
    }

    fn write(&self, s: &BTreeMap<String, Entry>) -> Result<()> {
        GENERATION.fetch_add(1, Ordering::SeqCst);
        std::fs::create_dir_all(&self.root)?;
        let tmp = self.root.join("state.json.part");
        std::fs::write(&tmp, serde_json::to_vec_pretty(s)?)?;
        std::fs::rename(tmp, self.root.join("state.json"))?;
        Ok(())
    }

    /// The folder holding an item's versions.
    fn item_dir(&self, kind: &Kind) -> PathBuf {
        match kind.group.home {
            Some(home) if !cfg!(test) => home().join(&*kind.name),
            _ => self.root.join(kind.key()),
        }
    }

    fn folder(&self, kind: &Kind, version: u64) -> PathBuf {
        self.item_dir(kind).join(version.to_string())
    }

    /// Whether a version's files are all on disk with their signed sizes (their SHA-256 was
    /// checked as they arrived).
    fn on_disk(&self, kind: &Kind, v: &Version) -> bool {
        let dir = self.folder(kind, v.version);
        v.files.iter().all(|f| {
            std::fs::metadata(dir.join(&f.name)).is_ok_and(|m| m.len() == f.size || kind.locked && m.len() == crate::own_models::locked_len(f.size))
        })
    }

    /// The folder of the version in use, or None for the one shipped with the app.
    pub fn active(&self, kind: &Kind) -> Option<(u64, PathBuf)> {
        let e = self.entry(kind);
        let v = e.active.filter(|v| v.version > kind.shipped && !(v.serial > 0 && e.revoked.contains(&v.serial)))?;
        self.on_disk(kind, &v).then(|| (v.version, self.folder(kind, v.version)))
    }

    /// The model's safe point: a ready version goes into use. True when what's in use changed.
    /// Never while a game is being played.
    pub fn take(&self, kind: &Kind) -> bool {
        if (self.playing)() {
            return false;
        }
        let mut e = self.entry(kind);
        let Some(ready) = e.ready.take() else { return false };
        if !ready.files.is_empty() && !self.on_disk(kind, &ready) {
            let _ = self.save(kind, e);
            return false;
        }
        e.active = (!ready.files.is_empty()).then_some(ready);
        let version = e.active.as_ref().map_or(0, |v| v.version);
        if self.save(kind, e).is_err() {
            return false;
        }
        log(&format!("{} {}: version {version} in use ({})", kind.name, if version == 0 { "back to the shipped version" } else { "updated" }, kind.swaps));
        true
    }

    /// The version in use didn't load: back to the shipped one. Its serial stays taken, so the same
    /// manifest isn't downloaded again; a newer one is.
    pub fn refuse(&self, kind: &Kind, why: &str) {
        let mut e = self.entry(kind);
        if let Some(v) = e.active.take() {
            log(&format!("{}: version {} didn't load ({why}); back to the shipped version", kind.name, v.version));
            let _ = self.save(kind, e);
        }
    }

    /// Checks one model's manifest and downloads a newer version, which then waits for the model's
    /// safe point. Ok(true) when a version became ready.
    pub fn check(&self, kind: &Kind, source: &dyn Source, keys: &[(&str, &str)], panoram: &str) -> Result<bool> {
        let go = || !(self.playing)();
        if keys.is_empty() || !go() {
            return Ok(false);
        }
        let Some(doc) = source.doc(kind)? else { return Ok(false) };
        if !go() {
            return Ok(false);
        }
        let mut e = self.entry(kind);
        let m = match accept(&doc, keys, kind, &e, panoram)? {
            Plan::Shipped(serial) => {
                e.serial = serial;
                e.ready = Some(Version::default());
                self.save(kind, e)?;
                log(&format!("{}: back to the shipped version at its next safe point", kind.name));
                return Ok(true);
            }
            Plan::Withdraw(m) => {
                e.serial = m.serial;
                e.revoked = merged(&e.revoked, &m.revoked);
                e.active = None;
                e.ready = None;
                e.withdrawn = true;
                self.save(kind, e)?;
                let _ = std::fs::remove_dir_all(self.item_dir(kind));
                log(&format!("{}: withdrawn by Projord (serial {})", kind.key(), m.serial));
                return Ok(true);
            }
            Plan::Get(m) => m,
        };
        let dir = self.folder(kind, m.version);
        std::fs::create_dir_all(&dir)?;
        for f in &m.files {
            let to = dir.join(&f.name);
            let here = std::fs::metadata(&to).is_ok_and(|md| md.len() == f.size || kind.locked && md.len() == crate::own_models::locked_len(f.size));
            if here && crate::own_models::sha256(&to).is_ok_and(|s| s.eq_ignore_ascii_case(&f.sha256)) {
                if kind.locked {
                    crate::own_models::lock(&to)?;
                }
                continue;
            }
            let part = dir.join(format!("{}.part", f.name));
            shown_add(f.size, true);
            let mut out = Hashing { file: std::fs::File::create(&part)?, sha: Sha256::new(), size: 0, limit: f.size };
            let got = source.file(kind, m.version, &f.name, f.size, &mut out, &go);
            let sha = crate::fetch::hex(&out.sha.finalize_reset());
            let size = out.size;
            drop(out.file);
            if let Err(err) = got {
                let _ = std::fs::remove_file(&part);
                return if err.is::<Paused>() { Ok(false) } else { Err(err) };
            }
            if size != f.size || !sha.eq_ignore_ascii_case(&f.sha256) {
                let _ = std::fs::remove_file(&part);
                bail!("{} came {size} bytes with SHA-256 {sha}, not the signed {} bytes {}", f.name, f.size, f.sha256);
            }
            std::fs::rename(&part, &to)?;
            if kind.locked {
                crate::own_models::lock(&to)?;
            }
        }
        e.serial = m.serial;
        e.revoked = merged(&e.revoked, &m.revoked);
        e.withdrawn = false;
        e.ready = Some(Version { version: m.version, files: m.files.clone(), serial: m.serial });
        self.save(kind, e)?;
        log(&format!("{}: version {} downloaded; in use {}", kind.name, m.version, kind.swaps));
        Ok(true)
    }

    /// Removes the folders of versions neither in use nor ready (a file still open stays until
    /// the next try). Only version folders: anything else there (a widget's saved state) stays.
    fn tidy(&self, kind: &Kind) {
        let e = self.entry(kind);
        let keep: Vec<String> = [e.active, e.ready].into_iter().flatten().map(|v| v.version.to_string()).collect();
        let Ok(dirs) = std::fs::read_dir(self.item_dir(kind)) else { return };
        for d in dirs.flatten() {
            let name = d.file_name().to_string_lossy().into_owned();
            if d.path().is_dir() && name.bytes().all(|b| b.is_ascii_digit()) && !keep.contains(&name) {
                let _ = std::fs::remove_dir_all(d.path());
            }
        }
    }
}

/// Writes a download to its file, hashing it and refusing more than `limit` bytes.
struct Hashing {
    file: std::fs::File,
    sha: Sha256,
    size: u64,
    limit: u64,
}

impl Write for Hashing {
    fn write(&mut self, b: &[u8]) -> std::io::Result<usize> {
        self.size += b.len() as u64;
        if self.size > self.limit {
            return Err(std::io::Error::other("bigger than its signed size"));
        }
        self.sha.update(b);
        self.file.write_all(b)?;
        shown_add(b.len() as u64, false);
        Ok(b.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        self.file.flush()
    }
}

fn log(line: &str) {
    crate::logs::append("models", line);
}

/// This computer's store, under the models folder.
fn store() -> &'static Store {
    static S: std::sync::OnceLock<Store> = std::sync::OnceLock::new();
    S.get_or_init(|| Store::open(crate::config::models_dir().join("updates"), crate::neural::awake::playing))
}

/// The folder of the version of `kind` in use, or None for the one shipped with the app.
pub fn active(kind: &Kind) -> Option<PathBuf> {
    if cfg!(test) {
        return None;
    }
    store().active(kind).map(|(_, dir)| dir)
}

/// A file of the version of `kind` in use, if it has one of its own.
pub fn file(kind: &Kind, name: &str) -> Option<PathBuf> {
    active(kind).map(|d| d.join(name)).filter(|p| p.exists())
}

/// The model's safe point: call it only where the model isn't in use (between utterances, between
/// replies, before it loads). True when a new version is now in use and the model should load
/// again. Never during a game.
pub fn take(kind: &Kind) -> bool {
    !cfg!(test) && store().take(kind)
}

/// The version of `kind` in use didn't load: it goes back to the version shipped with the app.
pub fn refuse(kind: &Kind, why: &anyhow::Error) {
    if !cfg!(test) {
        store().refuse(kind, &format!("{why:#}"));
    }
}

static CHECKING: AtomicBool = AtomicBool::new(false);

/// Grows with every change to what this computer has (a version ready or in use, a withdrawal, a
/// revocation): code running an item compares it and asks [`active`] again when it moved.
static GENERATION: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

pub fn generation() -> u64 {
    GENERATION.load(Ordering::SeqCst)
}

/// What [`skill`] found for a program.
#[derive(Debug, PartialEq)]
pub enum Found {
    /// The skill's file, checked against its signed manifest.
    File(PathBuf),
    /// Projord withdrew it: nothing may run, here or from the old path.
    Withdrawn,
    /// This path has nothing for it (no document yet, or it can't be reached).
    Nothing,
}

/// A program's game skill through this path: checks its signed manifest now (the program is in
/// front and play hasn't started, so this is its safe point), downloads a newer version and puts
/// it in use. A record from skill.rs's own path (its highest serial and revoked serials) seeds the
/// first check, so an old file can't be played again here.
pub fn skill(slug: &str) -> Found {
    if cfg!(test) || SKILLS.keys.is_empty() {
        return Found::Nothing;
    }
    let Some(kind) = named(&SKILLS, slug) else { return Found::Nothing };
    let s = store();
    if !s.knows(&kind) {
        let (highest, revoked) = crate::skill::old_serials(slug);
        if highest > 0 || !revoked.is_empty() {
            let _ = s.save(&kind, Entry { serial: highest.saturating_sub(1), revoked: merged(&revoked, &[]), ..Entry::default() });
        }
    }
    if let Err(e) = s.check(&kind, &Server::new(), SKILLS.keys, env!("CARGO_PKG_VERSION")) {
        log(&format!("{}: {e:#}", kind.key()));
    }
    s.take(&kind);
    s.tidy(&kind);
    found_in(s, &kind)
}

/// The downloaded widget `name`: checks its signed manifest now (it's being opened, its safe
/// point), downloads a newer version and puts it in use. Its folder, or why there's none. The
/// caller records the widget as an item first (items.rs), since its files go in that item's folder.
pub fn widget(name: &str) -> Result<PathBuf> {
    let kind = named(&WIDGETS, name).ok_or_else(|| anyhow!("{name} isn't a widget's name"))?;
    if cfg!(test) || WIDGETS.keys.is_empty() {
        bail!("this build doesn't download widgets");
    }
    let s = store();
    let checked = s.check(&kind, &Server::new(), WIDGETS.keys, env!("CARGO_PKG_VERSION"));
    s.take(&kind);
    s.tidy(&kind);
    if let Some((_, dir)) = s.active(&kind) {
        return Ok(dir);
    }
    if s.entry(&kind).withdrawn {
        bail!("Projord withdrew the {name} widget");
    }
    checked?;
    bail!("Projord has no widget called {name}")
}

/// The folder of the version of the pack `name` in `group` in use, fetching nothing (packs.rs).
pub fn pack_dir(group: &'static Group, name: &str) -> Option<PathBuf> {
    if cfg!(test) {
        return None;
    }
    store().active(&named(group, name)?).map(|(_, dir)| dir)
}

/// A file of the pack `name` in `group` in use, read and checked against the SHA-256 its signed
/// manifest gave. None when there's no such pack or file here, or the file changed.
pub fn pack_file(group: &'static Group, name: &str, file: &str) -> Option<Vec<u8>> {
    if cfg!(test) {
        return None;
    }
    let kind = named(group, name)?;
    let (_, dir) = store().active(&kind)?;
    let version = store().entry(&kind).active?;
    let entry = version.files.iter().find(|f| f.name == file)?;
    let bytes = std::fs::read(dir.join(file)).ok()?;
    use sha2::Digest;
    let sha = format!("{:x}", sha2::Sha256::digest(&bytes));
    (sha == entry.sha256.to_lowercase()).then_some(bytes)
}

/// The folder of the version of widget `name` in use, fetching nothing. None when it isn't here,
/// or was revoked or withdrawn.
pub fn widget_dir(name: &str) -> Option<PathBuf> {
    if cfg!(test) {
        return None;
    }
    store().active(&named(&WIDGETS, name)?).map(|(_, dir)| dir)
}

/// The widget `name` was removed (items.rs): this computer forgets it, so no check brings it back.
pub fn forget_widget(name: &str) {
    if let (false, Some(kind)) = (cfg!(test), named(&WIDGETS, name)) {
        let _ = store().forget(&kind);
    }
}

/// What the store has for a skill: its file, a withdrawal, or nothing.
fn found_in(s: &Store, kind: &Kind) -> Found {
    if let Some((_, dir)) = s.active(kind) {
        return Found::File(dir.join("model.bin"));
    }
    if s.entry(kind).withdrawn {
        return Found::Withdrawn;
    }
    Found::Nothing
}

/// Notified when projord-game's download ends, and when a task is stopped (lanes.rs `wake`), so
/// autoplay waiting for its first download wakes at once.
pub static GAME_FETCHED: crate::waits::Signal = crate::waits::Signal::new();

/// Whether projord-game is downloading now ([`want_game`] started it).
pub fn game_fetching() -> bool {
    CHECKING.load(Ordering::SeqCst)
}
static LAST: Mutex<Option<Instant>> = Mutex::new(None);

/// Checks every model's manifest in the background, on the events app updates use: `first` at
/// start; otherwise (sleep, lock, unlock) at most once in [`RECHECK`]. Nothing during a game, in
/// debug builds, with `PANORAM_NO_UPDATE=1`, or while this build has no model key.
pub fn check(first: bool) {
    if cfg!(test) || cfg!(debug_assertions) || MODEL_KEYS.is_empty() || std::env::var_os("PANORAM_NO_UPDATE").is_some_and(|v| v == "1") {
        return;
    }
    if crate::neural::awake::playing() || CHECKING.swap(true, Ordering::SeqCst) {
        return;
    }
    {
        let mut last = LAST.lock().unwrap_or_else(|e| e.into_inner());
        if !first && last.is_some_and(|t| t.elapsed() < RECHECK) {
            CHECKING.store(false, Ordering::SeqCst);
            return;
        }
        *last = Some(Instant::now());
    }
    let started = std::thread::Builder::new().name("model updates".into()).spawn(|| {
        crate::player::lowest_priority();
        let server = Server::new();
        let s = store();
        for kind in KINDS {
            if crate::neural::awake::playing() {
                break;
            }
            if !here(kind) {
                continue;
            }
            if let Err(e) = s.check(kind, &server, kind.group.keys, env!("CARGO_PKG_VERSION")) {
                log(&format!("{}: {e:#}", kind.name));
            }
            s.tidy(kind);
        }
        // Panoram's own packs (packs.rs): fetched without being asked for, in use at once.
        for (group, name) in crate::packs::all() {
            if crate::neural::awake::playing() {
                break;
            }
            if group.keys.is_empty() {
                continue;
            }
            let Some(kind) = named(group, &name) else { continue };
            if group.name == WIDGETS.name && crate::items::path(&format!("widget:{name}"), crate::items::Kind::Widget, &name, &format!("widgets/{name}")).is_err() {
                continue;
            }
            if let Err(e) = s.check(&kind, &server, group.keys, env!("CARGO_PKG_VERSION")) {
                log(&format!("{}: {e:#}", kind.key()));
            }
            s.take(&kind);
            s.tidy(&kind);
        }
        // Named items this computer has (skills): newer versions, revocations and withdrawals.
        for kind in s.named_here() {
            if crate::neural::awake::playing() {
                break;
            }
            if let Err(e) = s.check(&kind, &server, kind.group.keys, env!("CARGO_PKG_VERSION")) {
                log(&format!("{}: {e:#}", kind.key()));
            }
            s.tidy(&kind);
        }
        CHECKING.store(false, Ordering::SeqCst);
    });
    if started.is_err() {
        CHECKING.store(false, Ordering::SeqCst);
    }
}

/// Whether someone on this computer has asked Pano to play a game: only then is projord-game
/// checked for and downloaded (a mark in the updates folder, kept across starts).
pub fn wanted() -> bool {
    !cfg!(test) && crate::config::models_dir().join("updates").join("projord-game.wanted").exists()
}

/// The first time Pano is asked to play: marks projord-game as wanted and checks for it now, in
/// the background at low priority, instead of waiting for the next start or sleep. Not while a
/// game is played, in tests, or while this build has no model key.
/// Whether Panoram fetches models at all: signed models are on (a key in [`MODEL_KEYS`]), and
/// it isn't a test.
pub fn can_fetch() -> bool {
    !cfg!(test) && !MODEL_KEYS.is_empty()
}

/// Whether projord-game can play here: it's on this computer, or Panoram can fetch it
/// (`autoplay`'s first call does, [`want_game`]). Fetches nothing.
pub fn game_can_play() -> bool {
    file(&PROJORD_GAME, "model.bin").is_some() || can_fetch()
}

pub fn want_game() -> bool {
    if cfg!(test) || MODEL_KEYS.is_empty() || crate::neural::awake::playing() {
        return false;
    }
    let dir = crate::config::models_dir().join("updates");
    let _ = std::fs::create_dir_all(&dir);
    let _ = std::fs::write(dir.join("projord-game.wanted"), b"");
    if CHECKING.swap(true, Ordering::SeqCst) {
        return true;
    }
    let started = std::thread::Builder::new().name("game model download".into()).spawn(|| {
        crate::player::lowest_priority();
        // Someone asked for it and waits: the orb and the progress widget show the download, as
        // every download does (fetch.rs, orb.rs `transfer`, transfers.rs).
        let _shown = crate::orb::transfer();
        SHOWN.set(Some(("Projord's game model", None)));
        let s = store();
        let (mut failed, mut ready) = (false, false);
        for kind in [&PROJORD_GAME, &PROJORD_GAME_FILLER] {
            match s.check(kind, &Server::new(), kind.group.keys, env!("CARGO_PKG_VERSION")) {
                Ok(r) => ready |= r,
                Err(e) => {
                    log(&format!("{}: {e:#}", kind.name));
                    failed = true;
                }
            }
            s.tidy(kind);
        }
        // Done, failed, or paused for a game (nothing to show: it carries on later).
        match SHOWN.take() {
            Some((_, Some(t))) if failed => t.fail(),
            Some((_, Some(t))) if ready => t.finish(),
            _ => {}
        }
        CHECKING.store(false, Ordering::SeqCst);
        GAME_FETCHED.notify();
    });
    if started.is_err() {
        CHECKING.store(false, Ordering::SeqCst);
        return false;
    }
    true
}

/// `Panoram --model-check <model> <folder>`: loads a candidate's files with this Panoram's own
/// engine and runs them once. Gate runs it on the exact files before a candidate can be signed.
pub fn engine_check(name: &str, dir: &Path) -> Result<String> {
    let kind = KINDS.iter().find(|k| k.name == name).ok_or_else(|| anyhow!("no model called {name}"))?;
    let Files::Only(files) = kind.files else { bail!("{name} has no fixed files") };
    for f in files {
        if !dir.join(f).is_file() {
            bail!("{} is missing {f}", dir.display());
        }
    }
    let t = Instant::now();
    let silence = vec![0f32; 16_000 * 2];
    let what = match &*kind.name {
        "hearing" => {
            let mut stt = crate::whisper::Stt::load(dir)?;
            stt.set_language(crate::lang::default())?;
            let heard = stt.transcribe(&silence)?;
            format!("heard {:?} in two seconds of silence", heard.trim())
        }
        "voice" => {
            let model = crate::voices::Model::load_with(&crate::voices::dir(), &dir.join("kokoro.safetensors"))?;
            let said = model.say_with(&crate::voice::voice(), "Hello.", 1.0, crate::intonation::Contour::Level)?;
            format!("said a word: {} samples", said.samples.len())
        }
        "voiceprint" => {
            let mut m = crate::voiceprint::Model::load(dir, true)?;
            let tone: Vec<f32> = (0..16_000 * 2).map(|i| (i as f32 * 0.05).sin() * 0.1).collect();
            let e = m.embed(&tone, 2)?;
            format!("read a print: {} numbers", e.map_or(0, |e| e.len()))
        }
        "name-sounds" => {
            let r = crate::phones::Recognizer::load(&dir.join("zipa-small.onnx"))?;
            let tone: Vec<f32> = (0..16_000 * 2).map(|i| (i as f32 * 0.05).sin() * 0.1).collect();
            format!("heard {} sounds", r.phones(&tone)?.len())
        }
        "wake" => {
            let mut m = crate::wake::Model::load(&dir.join("wake.onnx"))?;
            format!("silence heard as the name: {}", m.hears_name(&silence))
        }
        "router" => {
            let r = crate::router_model::Runner::load(&dir.join("model.gguf"))?;
            let user = crate::router::prompt_with(&[], &[], "Open Chrome.", None, None, &[], None);
            let st = r.prompt(&crate::router::gate_system(), &user)?;
            let (label, p) = r.best_label(&st, &["command", "ignore", "stop"])?;
            format!("routed \"Open Chrome.\": {label} ({:.0}%)", p * 100.0)
        }
        "setup" => {
            let bytes = crate::own_models::read(&dir.join("setup.bin"))?;
            let m = crate::understand::Model::parse(&bytes).ok_or_else(|| anyhow!("setup.bin doesn't load"))?;
            if !crate::setup_model::fits(&m) {
                bail!("setup.bin doesn't have a head with exactly each setup step's tools");
            }
            "every setup step's head has its tools".to_string()
        }
        "local-router" => {
            let bytes = crate::own_models::read(&dir.join("local-router.bin"))?;
            let j = crate::local_router::command_chance(&bytes, "Open Chrome.").ok_or_else(|| anyhow!("local-router.bin isn't a router file this Panoram reads"))?;
            format!("judged \"Open Chrome.\": {:.0}% a command for Pano", j * 100.0)
        }
        "projord-game" => {
            let mut net = crate::game::Net::load(&dir.join("model.bin"))?;
            net.set_instruction("");
            let m = net.manifest.clone();
            let frame = vec![128u8; (m.width * m.height * 3) as usize];
            let d = net.step(&frame)?;
            format!("one step on a grey frame: {} sub-steps, runs on the {}", d.steps.len(), net.describe())
        }
        "projord-game-filler" => {
            let mut f = crate::game::Filler::load(&dir.join("filler.bin"))?;
            let v = f.speed(&[(0.1, 0.0); 5], 10.0, 5.0, &[(0.1, 0.0)], &[])?;
            format!("one step: mouse speed ({:.3}, {:.3}) px/ms, runs on the {}", v.0, v.1, f.describe())
        }
        "maths-reader" => {
            let rd = crate::maths_reader::Reader::load(dir)?;
            let blank = image::RgbaImage::from_pixel(64, 32, image::Rgba([255, 255, 255, 255]));
            format!("read a blank picture as {:?}", rd.read(&blank)?)
        }
        "turn-wait" => {
            let bytes = std::fs::read(dir.join("pauses-start.json"))?;
            let cells = crate::turn_wait::start_cells(&bytes).ok_or_else(|| anyhow!("pauses-start.json isn't a set of starting pauses Panoram reads"))?;
            format!("read starting pauses for {} situations", cells.len())
        }
        _ => bail!("no load check for {name}"),
    };
    Ok(format!("{name}: loaded and ran on this Panoram ({}) in {:.0} ms; {what}", env!("CARGO_PKG_VERSION"), t.elapsed().as_secs_f64() * 1000.0))
}

#[cfg(test)]
mod tests {
    use super::*;
    use ring::signature::{Ed25519KeyPair, KeyPair as _};
    use std::sync::atomic::AtomicUsize;

    const B64: base64::engine::GeneralPurpose = base64::engine::general_purpose::STANDARD;

    fn key(seed: u8) -> (Ed25519KeyPair, String) {
        use base64::Engine as _;
        let k = Ed25519KeyPair::from_seed_unchecked(&[seed; 32]).unwrap();
        let public = B64.encode(k.public_key().as_ref());
        (k, public)
    }

    fn doc(k: &Ed25519KeyPair, kid: &str, manifest: &serde_json::Value) -> Vec<u8> {
        use base64::Engine as _;
        let text = manifest.to_string();
        let sig = B64.encode(k.sign(&signed_bytes(&text)).as_ref());
        serde_json::json!({ "manifest": text, "signature": format!("{kid}:{sig}") }).to_string().into_bytes()
    }

    #[test]
    fn the_retired_key_is_never_trusted() {
        assert!(MODEL_KEYS.iter().all(|(id, _)| !RETIRED_KEYS.contains(id)));
        let (k, public) = key(9);
        let text = manifest(2, 1).to_string();
        use base64::Engine as _;
        let sig = B64.encode(k.sign(&signed_bytes(&text)).as_ref());
        assert!(signed_with(DOMAIN, &[("m2", &public)], &text, &format!("m2:{sig}")));
        assert!(!signed_with(DOMAIN, &[("m1", &public)], &text, &format!("m1:{sig}")));
    }

    /// A document Gate's cloud signer signed with c1 through Cloud KMS and published (signing-test, a
    /// model name Panoram never downloads; Dec 26, 2026).
    const KMS_DOC: &str = r#"{"manifest":"{\"format\":1,\"model\":\"signing-test\",\"version\":2,\"serial\":2,\"rollback\":false,\"min_panoram\":\"0.5.3\",\"files\":[{\"name\":\"test.bin\",\"size\":57,\"sha256\":\"adbb9bafa7c8a4af7233b667cc3890231aa998270ba9e28eafdd185951ddea81\"}],\"scores\":{\"test\":1}}","signature":"c1:ocLcbhh7hC9DwoGn2MJ1UMj0fnxkZB6en4E4KB3QTQ619zEJY+xs9eUF240acHk1nk4Y5/ael4m+srx42Xy5Bg=="}"#;

    #[test]
    fn a_document_signed_through_cloud_kms_checks_out_with_c1() {
        let d: serde_json::Value = serde_json::from_str(KMS_DOC).unwrap();
        let (text, sig) = (d["manifest"].as_str().unwrap(), d["signature"].as_str().unwrap());
        assert!(sig.starts_with("c1:"));
        assert!(signed_with(DOMAIN, MODEL_KEYS, text, sig));
        // Changed by one character, it doesn't.
        assert!(!signed_with(DOMAIN, MODEL_KEYS, &text.replace("\"serial\":2", "\"serial\":3"), sig));
    }

    const BODY: &[u8] = b"weights of a better wake model";

    fn manifest(version: u64, serial: u64) -> serde_json::Value {
        serde_json::json!({
            "format": 1, "model": "wake", "version": version, "serial": serial, "rollback": false,
            "min_panoram": "0.5.0", "scores": { "held_out": 0.97 },
            "files": [{ "name": "wake.onnx", "size": BODY.len(), "sha256": crate::fetch::hex(&Sha256::digest(BODY)) }],
        })
    }

    /// A stand-in for Projord's server: one document and the file's bytes, counting requests.
    struct Fake {
        doc: Mutex<Option<Vec<u8>>>,
        body: Vec<u8>,
        asked: AtomicUsize,
        /// Called after each block: lets a test start a game mid-download.
        after_block: fn(),
    }

    impl Fake {
        fn new(doc: Vec<u8>) -> Fake {
            Fake { doc: Mutex::new(Some(doc)), body: BODY.to_vec(), asked: AtomicUsize::new(0), after_block: || {} }
        }
    }

    impl Source for Fake {
        fn doc(&self, _: &Kind) -> Result<Option<Vec<u8>>> {
            self.asked.fetch_add(1, Ordering::SeqCst);
            Ok(self.doc.lock().unwrap().clone())
        }
        fn file(&self, _: &Kind, _: u64, _: &str, _: u64, to: &mut dyn Write, go: &dyn Fn() -> bool) -> Result<()> {
            self.asked.fetch_add(1, Ordering::SeqCst);
            for block in self.body.chunks(4) {
                if !go() {
                    bail!(Paused);
                }
                to.write_all(block)?;
                (self.after_block)();
            }
            Ok(())
        }
    }

    fn temp() -> PathBuf {
        static N: AtomicUsize = AtomicUsize::new(0);
        let d = std::env::temp_dir().join(format!("panoram-model-update-{}-{}", std::process::id(), N.fetch_add(1, Ordering::SeqCst)));
        let _ = std::fs::remove_dir_all(&d);
        d
    }

    fn not_playing() -> bool {
        false
    }

    /// Each test that plays a game has its own flag, so tests running at once don't meet.
    macro_rules! game_flag {
        ($name:ident, $playing:ident) => {
            static $name: AtomicBool = AtomicBool::new(false);
            fn $playing() -> bool {
                $name.load(Ordering::SeqCst)
            }
        };
    }

    fn keys(public: &str) -> Vec<(&'static str, &'static str)> {
        vec![("m2", Box::leak(public.to_string().into_boxed_str()))]
    }

    #[test]
    fn only_a_signed_manifest_for_this_model_and_panoram_is_taken() {
        let (k, public) = key(1);
        let (other, _) = key(2);
        let keys = keys(&public);
        let e = Entry::default();
        assert!(matches!(accept(&doc(&k, "m2", &manifest(1, 1)), &keys, &WAKE, &e, "0.5.2"), Ok(Plan::Get(_))));
        // Another key, an unknown key id, a changed text.
        assert!(accept(&doc(&other, "m2", &manifest(1, 1)), &keys, &WAKE, &e, "0.5.2").is_err());
        assert!(accept(&doc(&k, "m3", &manifest(1, 1)), &keys, &WAKE, &e, "0.5.2").is_err());
        let mut d: serde_json::Value = serde_json::from_slice(&doc(&k, "m2", &manifest(1, 1))).unwrap();
        d["manifest"] = d["manifest"].as_str().unwrap().replace("\"version\":1", "\"version\":9").into();
        assert!(accept(d.to_string().as_bytes(), &keys, &WAKE, &e, "0.5.2").is_err());
        // Signed for another model.
        assert!(accept(&doc(&k, "m2", &manifest(1, 1)), &keys, &HEARING, &e, "0.5.2").is_err());
        // A skill-style or update-style signature over the bare text doesn't pass: the domain line.
        let text = manifest(1, 1).to_string();
        let bare = { use base64::Engine as _; B64.encode(k.sign(text.as_bytes()).as_ref()) };
        let d = serde_json::json!({ "manifest": text, "signature": format!("m2:{bare}") }).to_string();
        assert!(accept(d.as_bytes(), &keys, &WAKE, &e, "0.5.2").is_err());
        // No keys: nothing.
        assert!(accept(&doc(&k, "m2", &manifest(1, 1)), &[], &WAKE, &e, "0.5.2").is_err());
    }

    #[test]
    fn refuses_a_model_that_needs_a_newer_panoram() {
        let (k, public) = key(1);
        let keys = keys(&public);
        let mut m = manifest(1, 1);
        m["min_panoram"] = "0.6.0".into();
        let err = accept(&doc(&k, "m2", &m), &keys, &WAKE, &Entry::default(), "0.5.2").unwrap_err();
        assert!(format!("{err}").contains("needs Panoram 0.6.0"), "{err}");
        assert!(accept(&doc(&k, "m2", &m), &keys, &WAKE, &Entry::default(), "0.6.0").is_ok());
        assert!(accept(&doc(&k, "m2", &m), &keys, &WAKE, &Entry::default(), "0.10.1").is_ok());
    }

    #[test]
    fn an_old_manifest_cant_roll_back_unless_marked() {
        let (k, public) = key(1);
        let keys = keys(&public);
        let have = Entry { serial: 5, active: Some(Version { version: 3, ..Version::default() }), ..Entry::default() };
        // An older version, newer serial, not marked: refused.
        assert!(accept(&doc(&k, "m2", &manifest(2, 6)), &keys, &WAKE, &have, "0.5.2").is_err());
        // The same version again: refused.
        assert!(accept(&doc(&k, "m2", &manifest(3, 6)), &keys, &WAKE, &have, "0.5.2").is_err());
        // An old manifest played again (old serial), even a newer version: refused.
        assert!(accept(&doc(&k, "m2", &manifest(4, 5)), &keys, &WAKE, &have, "0.5.2").is_err());
        // A rollback, marked, with a newer serial: taken, to that version or to the shipped one.
        let mut back = manifest(2, 6);
        back["rollback"] = true.into();
        assert!(matches!(accept(&doc(&k, "m2", &back), &keys, &WAKE, &have, "0.5.2"), Ok(Plan::Get(m)) if m.version == 2));
        back["version"] = 0.into();
        assert_eq!(accept(&doc(&k, "m2", &back), &keys, &WAKE, &have, "0.5.2").unwrap(), Plan::Shipped(6));
        // A marked rollback played again after it was taken: refused by its serial.
        let after = Entry { serial: 6, ..have.clone() };
        assert!(accept(&doc(&k, "m2", &back), &keys, &WAKE, &after, "0.5.2").is_err());
        // A version at or below the shipped one is never downloaded forward (setup ships 1).
        let mut m = manifest(1, 1);
        m["model"] = "setup".into();
        m["files"][0]["name"] = "setup.bin".into();
        assert!(accept(&doc(&k, "m2", &m), &keys, &SETUP, &Entry::default(), "0.5.2").is_err());
    }

    #[test]
    fn only_the_files_the_model_reads_with_a_size_and_hash() {
        let (k, public) = key(1);
        let keys = keys(&public);
        for (field, value) in [("name", serde_json::json!("../evil.dll")), ("name", "other.onnx".into()), ("sha256", "abc".into()), ("size", 0.into())] {
            let mut m = manifest(1, 1);
            m["files"][0][field] = value;
            assert!(accept(&doc(&k, "m2", &m), &keys, &WAKE, &Entry::default(), "0.5.2").is_err(), "{field}");
        }
        let mut m = manifest(1, 1);
        m["files"][0]["size"] = (WAKE.max_bytes + 1).into();
        assert!(accept(&doc(&k, "m2", &m), &keys, &WAKE, &Entry::default(), "0.5.2").is_err());
    }

    #[test]
    fn only_https_from_projords_download_host() {
        assert!(allowed("https://builds.projord.com/models/updates/wake.json").is_ok());
        assert!(allowed("https://accounts.projord.com/models/t.1.s/updates/wake/1/wake.onnx").is_ok(), "a signed link");
        for bad in [
            "https://accounts.projord.com/api/me",
            "http://accounts.projord.com/models/t/updates/wake/1/wake.onnx",
            "http://builds.projord.com/models/updates/wake.json",
            "https://builds.projord.com:8443/x",
            "https://user@builds.projord.com/x",
            "https://builds.projord.com.evil.example/x",
            "https://github.com/x",
            "file:///C:/x",
        ] {
            assert!(allowed(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn a_wrong_or_cut_file_is_never_made_ready() {
        let (k, public) = key(1);
        let keys = keys(&public);
        let root = temp();
        let s = Store::open(root.clone(), not_playing);
        let mut fake = Fake::new(doc(&k, "m2", &manifest(1, 1)));
        fake.body = b"weights of a worse wake model!".to_vec();
        assert!(s.check(&WAKE, &fake, &keys, "0.5.2").is_err());
        fake.body = BODY[..10].to_vec();
        assert!(s.check(&WAKE, &fake, &keys, "0.5.2").is_err());
        fake.body = [BODY, b"more"].concat();
        assert!(s.check(&WAKE, &fake, &keys, "0.5.2").is_err());
        assert!(!s.take(&WAKE));
        assert_eq!(s.active(&WAKE), None);
        let _ = std::fs::remove_dir_all(root);
    }

    /// A version that arrives while the model is in use waits: what's in use changes only at the
    /// model's safe point ([`take`]), and survives a restart.
    #[test]
    fn a_version_arriving_during_use_waits_for_the_safe_point() {
        let (k, public) = key(1);
        let keys = keys(&public);
        let root = temp();
        let s = Store::open(root.clone(), not_playing);
        let fake = Fake::new(doc(&k, "m2", &manifest(1, 1)));
        assert!(s.check(&WAKE, &fake, &keys, "0.5.2").unwrap());
        // Downloaded and ready, but the model in use is still the shipped one.
        assert_eq!(s.active(&WAKE), None);
        // The safe point: now it's in use, with its exact file.
        assert!(s.take(&WAKE));
        let (v, dir) = s.active(&WAKE).unwrap();
        assert_eq!(v, 1);
        assert_eq!(std::fs::read(dir.join("wake.onnx")).unwrap(), BODY);
        assert!(!s.take(&WAKE), "nothing more to take");
        // The same manifest again: nothing downloaded twice.
        assert!(s.check(&WAKE, &fake, &keys, "0.5.2").is_err());
        // Kept across a restart.
        let again = Store::open(root.clone(), not_playing);
        assert_eq!(again.active(&WAKE).map(|a| a.0), Some(1));
        // Rolled back to the shipped version: again only at the safe point.
        let mut back = manifest(0, 2);
        back["rollback"] = true.into();
        *fake.doc.lock().unwrap() = Some(doc(&k, "m2", &back));
        assert!(again.check(&WAKE, &fake, &keys, "0.5.2").unwrap());
        assert_eq!(again.active(&WAKE).map(|a| a.0), Some(1));
        assert!(again.take(&WAKE));
        assert_eq!(again.active(&WAKE), None);
        let _ = std::fs::remove_dir_all(root);
    }

    /// Projord's own model is locked on this computer once it arrives, still counts as there, and
    /// reads back as the signed file.
    #[test]
    fn a_downloaded_model_is_locked_here() {
        crate::vault::reset_session();
        crate::vault::store::set_available(true);
        crate::computer_key::public_key().unwrap();
        let (k, public) = key(1);
        let keys = keys(&public);
        let root = temp();
        let s = Store::open(root.clone(), not_playing);
        let fake = Fake::new(doc(&k, "m2", &manifest(1, 1)));
        assert!(s.check(&WAKE, &fake, &keys, "0.5.2").unwrap());
        assert!(s.take(&WAKE));
        let (_, dir) = s.active(&WAKE).expect("a locked file still counts as there");
        let file = dir.join("wake.onnx");
        assert!(crate::own_models::is_locked(&file));
        assert_ne!(std::fs::read(&file).unwrap(), BODY);
        assert_eq!(crate::own_models::read(&file).unwrap(), BODY);
        crate::computer_key::delete();
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn a_version_that_doesnt_load_goes_back_to_the_shipped_one() {
        let (k, public) = key(1);
        let keys = keys(&public);
        let root = temp();
        let s = Store::open(root.clone(), not_playing);
        let fake = Fake::new(doc(&k, "m2", &manifest(1, 1)));
        assert!(s.check(&WAKE, &fake, &keys, "0.5.2").unwrap());
        assert!(s.take(&WAKE));
        s.refuse(&WAKE, "not a model");
        assert_eq!(s.active(&WAKE), None);
        // Its manifest isn't taken again; a newer version is.
        assert!(s.check(&WAKE, &fake, &keys, "0.5.2").is_err());
        let _ = std::fs::remove_dir_all(root);
    }

    /// While a game is played: no check (nothing is even asked of the server), no swap; a download
    /// under way stops at its next block. Each happens after the game.
    #[test]
    fn nothing_downloads_checks_or_swaps_while_a_game_plays() {
        game_flag!(GAME, playing);
        let (k, public) = key(1);
        let keys = keys(&public);
        let root = temp();
        let s = Store::open(root.clone(), playing);
        let fake = Fake::new(doc(&k, "m2", &manifest(1, 1)));

        GAME.store(true, Ordering::SeqCst);
        assert!(!s.check(&WAKE, &fake, &keys, "0.5.2").unwrap());
        assert_eq!(fake.asked.load(Ordering::SeqCst), 0, "the server was asked during a game");
        GAME.store(false, Ordering::SeqCst);

        // A game starts mid-download: it stops and nothing is ready.
        game_flag!(GAME2, playing2);
        let s2 = Store::open(root.clone(), playing2);
        let mut mid = Fake::new(doc(&k, "m2", &manifest(1, 1)));
        mid.after_block = || GAME2.store(true, Ordering::SeqCst);
        assert!(!s2.check(&WAKE, &mid, &keys, "0.5.2").unwrap());
        assert!(!s2.take(&WAKE));
        GAME2.store(false, Ordering::SeqCst);
        assert!(!std::fs::read_dir(root.join("wake").join("1")).unwrap().any(|f| f.is_ok_and(|f| f.path().extension().is_some_and(|x| x == "part"))));

        // After the game it downloads; a game at the safe point holds the swap until it ends.
        assert!(s.check(&WAKE, &fake, &keys, "0.5.2").unwrap());
        GAME.store(true, Ordering::SeqCst);
        assert!(!s.take(&WAKE), "swapped during a game");
        assert_eq!(s.active(&WAKE), None);
        GAME.store(false, Ordering::SeqCst);
        assert!(s.take(&WAKE));
        assert_eq!(s.active(&WAKE).map(|a| a.0), Some(1));
        let _ = std::fs::remove_dir_all(root);
    }

    /// projord-game: a version that arrives while a game is played goes into use only when play
    /// next starts (game.rs `model`, called before play begins), never during play.
    #[test]
    fn a_game_model_arriving_during_play_is_used_at_the_next_start() {
        game_flag!(PLAYS, playing);
        let (k, public) = key(1);
        let keys = keys(&public);
        let root = temp();
        let s = Store::open(root.clone(), playing);
        let game = |version: u64| {
            let mut m = manifest(version, version);
            m["model"] = "projord-game".into();
            m["files"][0]["name"] = "model.bin".into();
            doc(&k, "m2", &m)
        };
        let fake = Fake::new(game(1));
        assert!(s.check(&PROJORD_GAME, &fake, &keys, "0.5.2").unwrap());
        assert!(s.take(&PROJORD_GAME), "the first start takes version 1");
        // Play starts; version 2 is published meanwhile. Nothing is fetched while it plays.
        PLAYS.store(true, Ordering::SeqCst);
        *fake.doc.lock().unwrap() = Some(game(2));
        let asked = fake.asked.load(Ordering::SeqCst);
        assert!(!s.check(&PROJORD_GAME, &fake, &keys, "0.5.2").unwrap());
        assert_eq!(fake.asked.load(Ordering::SeqCst), asked, "the server was asked during play");
        // Between plays it downloads; a play that has started keeps version 1 to its end.
        PLAYS.store(false, Ordering::SeqCst);
        assert!(s.check(&PROJORD_GAME, &fake, &keys, "0.5.2").unwrap());
        PLAYS.store(true, Ordering::SeqCst);
        assert!(!s.take(&PROJORD_GAME), "swapped during play");
        assert_eq!(s.active(&PROJORD_GAME).map(|a| a.0), Some(1));
        // The next start takes it.
        PLAYS.store(false, Ordering::SeqCst);
        assert!(s.take(&PROJORD_GAME));
        let (v, dir) = s.active(&PROJORD_GAME).unwrap();
        assert_eq!(v, 2);
        assert!(dir.join("model.bin").exists());
        let _ = std::fs::remove_dir_all(root);
    }

    /// The safe points: [`take`] is called only where its model isn't in use, and never from the
    /// play loop (skill.rs, player.rs) or anything a game frame runs.
    #[test]
    fn takes_only_at_safe_points() {
        // (file, the function the call sits in, the model)
        const SAFE: &[(&str, &str, &str)] = &[
            ("ears.rs", "run", "HEARING"),
            ("voice.rs", "model", "VOICE"),
            ("voiceprint.rs", "work", "VOICEPRINT"),
            ("phones/mod.rs", "recognizer", "NAME_SOUNDS"),
            ("wake.rs", "load", "WAKE"),
            ("router_model/mod.rs", "model", "ROUTER"),
            ("setup_model.rs", "from_update", "SETUP"),
            ("local_router.rs", "from_update", "LOCAL_ROUTER"),
            ("game.rs", "model", "PROJORD_GAME"),
            ("game.rs", "model", "PROJORD_GAME_FILLER"),
            ("turn_wait.rs", "seed", "TURN_WAIT"),
            ("maths_reader/mod.rs", "with_reader", "MATHS_READER"),
        ];
        let src = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
        let mut found = vec![];
        let mut stack = vec![src.clone()];
        while let Some(d) = stack.pop() {
            for e in std::fs::read_dir(d).unwrap().flatten() {
                let p = e.path();
                if p.is_dir() {
                    stack.push(p);
                    continue;
                }
                if p.extension().is_none_or(|x| x != "rs") || p.ends_with("updates.rs") {
                    continue;
                }
                let rel = p.strip_prefix(&src).unwrap().to_string_lossy().replace('\\', "/");
                let text = std::fs::read_to_string(&p).unwrap();
                let mut func = String::new();
                for line in text.lines() {
                    let t = line.trim_start();
                    if let Some(rest) = t.strip_prefix("fn ").or_else(|| t.strip_prefix("pub fn ")).or_else(|| t.strip_prefix("pub(crate) fn ")) {
                        func = rest.split(['(', '<']).next().unwrap_or("").to_string();
                    }
                    if let Some(at) = line.find("updates::take(") {
                        let kind = line[at + "updates::take(".len()..].trim_start_matches('&').split(')').next().unwrap_or("").replace("crate::updates::", "");
                        found.push((rel.clone(), func.clone(), kind));
                    }
                    // skill.rs asks the update path only in fetch(), before play starts.
                    if (rel == "skill.rs" || rel == "player.rs") && line.contains("updates::") && !(rel == "skill.rs" && func == "fetch") {
                        panic!("{rel} (the play loop) calls into model_update: {}", line.trim());
                    }
                    // projord-game takes a new version only where play starts, never in its loop.
                    if rel == "game.rs" && line.contains("updates::") && func != "model" && func != "filler" && !t.starts_with("//") {
                        panic!("game.rs {func}() calls into model_update outside model() and filler(): {}", line.trim());
                    }
                }
            }
        }
        for (file, func, kind) in &found {
            assert!(SAFE.iter().any(|(f, n, k)| f == file && n == func && k == kind), "updates::take({kind}) in {file} {func}() isn't a listed safe point");
        }
        for (f, n, k) in SAFE {
            assert!(found.iter().any(|(file, func, kind)| file == f && func == n && kind == k), "the safe point {f} {n}() for {k} is gone");
        }
        // Every model on this path has its safe point.
        for kind in KINDS {
            assert!(SAFE.iter().any(|(_, _, k)| k.eq_ignore_ascii_case(&kind.name.replace('-', "_"))), "{} has no safe point", kind.name);
        }
    }

    #[test]
    fn no_key_means_no_updates_until_the_owner_makes_one() {
        // The model key is the owner's to make (docs/keys.md); until then nothing is checked.
        let root = temp();
        let s = Store::open(root.clone(), not_playing);
        let (k, _) = key(1);
        let fake = Fake::new(doc(&k, "m2", &manifest(1, 1)));
        assert!(!s.check(&WAKE, &fake, &[], "0.5.2").unwrap());
        assert_eq!(fake.asked.load(Ordering::SeqCst), 0);
        for (id, public) in MODEL_KEYS {
            assert!(!SKILL_OR_UPDATE.contains(public), "model key {id} is another path's key");
        }
        let _ = std::fs::remove_dir_all(root);
    }

    /// The update key and the skill key: the model key must be neither.
    const SKILL_OR_UPDATE: &[&str] = &["s1+CTFPjgwbP07uwFZJa66xJWiz0cXZGkbJ6h4JZcHk=", "m2gDbSXzM77CoFZE9BFoap6GYVHX54qzB1yenfOYAYY="];

    /// projord-ai/training/sign_model.mjs signs what this checks: run with
    /// PANORAM_MODEL_SIGNED=<a document it made with a test key> PANORAM_MODEL_PUBLIC=<its key>.
    #[test]
    #[ignore]
    fn checks_what_sign_model_makes() {
        let d = std::fs::read(std::env::var("PANORAM_MODEL_SIGNED").unwrap()).unwrap();
        let public = std::env::var("PANORAM_MODEL_PUBLIC").unwrap();
        let keys = keys(&public);
        let doc: Doc = serde_json::from_slice(&d).unwrap();
        let kid = doc.signature.split(':').next().unwrap().to_string();
        let keys: Vec<(&str, &str)> = keys.iter().map(|(_, p)| (Box::leak(kid.clone().into_boxed_str()) as &str, *p)).collect();
        let m: Manifest = serde_json::from_str(&doc.manifest).unwrap();
        let kind = KINDS.iter().find(|k| k.name == m.name).unwrap();
        println!("{:?}", accept(&d, &keys, kind, &Entry::default(), env!("CARGO_PKG_VERSION")).unwrap());
    }

    fn skill_doc(k: &Ed25519KeyPair, domain: &str, manifest: &serde_json::Value) -> Vec<u8> {
        use base64::Engine as _;
        let text = manifest.to_string();
        let sig = B64.encode(k.sign(&signed_bytes_in(domain, &text)).as_ref());
        serde_json::json!({ "manifest": text, "signature": format!("s1:{sig}") }).to_string().into_bytes()
    }

    fn skill_manifest(version: u64, serial: u64) -> serde_json::Value {
        serde_json::json!({
            "format": 2, "name": "terraria", "version": version, "serial": serial, "min_panoram": "0.5.0",
            "files": [{ "name": "model.bin", "size": BODY.len(), "sha256": crate::fetch::hex(&Sha256::digest(BODY)) }],
        })
    }

    fn skill_keys(public: &str) -> Vec<(&'static str, &'static str)> {
        vec![("s1", Box::leak(public.to_string().into_boxed_str()))]
    }

    #[test]
    fn named_items_have_plain_names() {
        assert_eq!(named(&SKILLS, "terraria").map(|k| k.key()), Some("skills/terraria".to_string()));
        for bad in ["", "../x", "Terraria", "a.b", "a/b", "a_b", ".x", &"x".repeat(65)] {
            assert!(named(&SKILLS, bad).is_none(), "{bad}");
        }
        // Models keep their plain key, so the records older copies wrote still count.
        assert_eq!(WAKE.key(), "wake");
    }

    #[test]
    fn one_groups_signature_never_passes_for_anothers() {
        let (k, public) = key(3);
        let kind = named(&SKILLS, "terraria").unwrap();
        let e = Entry::default();
        assert!(matches!(accept(&skill_doc(&k, SKILLS.domain, &skill_manifest(1, 1)), &skill_keys(&public), &kind, &e, "0.5.3"), Ok(Plan::Get(_))));
        // The same key and text under the model domain: refused as a skill.
        assert!(accept(&skill_doc(&k, DOMAIN, &skill_manifest(1, 1)), &skill_keys(&public), &kind, &e, "0.5.3").is_err());
        // A skill signature doesn't pass as a model, whatever the text says.
        let mut m = manifest(1, 1);
        m["format"] = 1.into();
        assert!(accept(&skill_doc(&k, SKILLS.domain, &m), &keys(&public), &WAKE, &e, "0.5.3").is_err());
        // A format 1 document isn't a skill's.
        let mut old = skill_manifest(1, 1);
        old["format"] = 1.into();
        assert!(accept(&skill_doc(&k, SKILLS.domain, &old), &skill_keys(&public), &kind, &e, "0.5.3").is_err());
        // Only model.bin.
        let mut other = skill_manifest(1, 1);
        other["files"][0]["name"] = "run.exe".into();
        assert!(accept(&skill_doc(&k, SKILLS.domain, &other), &skill_keys(&public), &kind, &e, "0.5.3").is_err());
    }

    #[test]
    fn a_model_cant_be_withdrawn_or_revoke() {
        let (k, public) = key(1);
        let mut m = manifest(2, 2);
        m["withdrawn"] = true.into();
        m["files"] = serde_json::json!([]);
        assert!(accept(&doc(&k, "m2", &m), &keys(&public), &WAKE, &Entry::default(), "0.5.3").is_err());
        let mut m = manifest(2, 2);
        m["revoked"] = serde_json::json!([1]);
        assert!(accept(&doc(&k, "m2", &m), &keys(&public), &WAKE, &Entry::default(), "0.5.3").is_err());
    }

    #[test]
    fn a_skill_arrives_is_withdrawn_and_comes_back() {
        let (k, public) = key(4);
        let keys = skill_keys(&public);
        let root = temp();
        let s = Store::open(root.clone(), not_playing);
        let kind = named(&SKILLS, "terraria").unwrap();
        let fake = Fake::new(skill_doc(&k, SKILLS.domain, &skill_manifest(1, 1)));
        assert!(s.check(&kind, &fake, &keys, "0.5.3").unwrap());
        assert!(s.take(&kind));
        let Found::File(path) = found_in(&s, &kind) else { panic!("no file") };
        assert_eq!(path, root.join("skills").join("terraria").join("1").join("model.bin"));
        assert_eq!(std::fs::read(&path).unwrap(), BODY);
        assert_eq!(s.named_here(), vec![named(&SKILLS, "terraria").unwrap()]);
        // Withdrawn: removed at once, and its serial never comes back.
        let w = serde_json::json!({ "format": 2, "name": "terraria", "version": 1, "serial": 2, "min_panoram": "0.5.0", "files": [], "withdrawn": true, "revoked": [1] });
        *fake.doc.lock().unwrap() = Some(skill_doc(&k, SKILLS.domain, &w));
        assert!(s.check(&kind, &fake, &keys, "0.5.3").unwrap());
        assert_eq!(found_in(&s, &kind), Found::Withdrawn);
        assert!(!root.join("skills").join("terraria").exists());
        assert!(s.named_here().is_empty());
        // The revoked serial, signed again with a newer serial number in the text: still refused.
        let mut again = skill_manifest(2, 1);
        again["serial"] = 1.into();
        *fake.doc.lock().unwrap() = Some(skill_doc(&k, SKILLS.domain, &again));
        assert!(s.check(&kind, &fake, &keys, "0.5.3").is_err());
        // A newer signed version brings it back, still revoking 1.
        let mut back = skill_manifest(2, 3);
        back["revoked"] = serde_json::json!([1]);
        *fake.doc.lock().unwrap() = Some(skill_doc(&k, SKILLS.domain, &back));
        assert!(s.check(&kind, &fake, &keys, "0.5.3").unwrap());
        assert!(s.take(&kind));
        assert!(matches!(found_in(&s, &kind), Found::File(_)));
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn a_revoked_serial_in_use_stops_being_used() {
        let (k, public) = key(5);
        let keys = skill_keys(&public);
        let root = temp();
        let s = Store::open(root.clone(), not_playing);
        let kind = named(&SKILLS, "terraria").unwrap();
        let fake = Fake::new(skill_doc(&k, SKILLS.domain, &skill_manifest(1, 1)));
        assert!(s.check(&kind, &fake, &keys, "0.5.3").unwrap());
        assert!(s.take(&kind));
        let g = generation();
        // Version 2 revokes version 1's serial: 1 isn't used even before 2 is taken.
        let mut next = skill_manifest(2, 2);
        next["revoked"] = serde_json::json!([1]);
        *fake.doc.lock().unwrap() = Some(skill_doc(&k, SKILLS.domain, &next));
        assert!(s.check(&kind, &fake, &keys, "0.5.3").unwrap());
        assert!(generation() > g);
        assert_eq!(s.active(&kind), None);
        assert!(s.take(&kind));
        assert_eq!(s.active(&kind).map(|a| a.0), Some(2));
        let _ = std::fs::remove_dir_all(root);
    }

    /// Documents projord-ai/training/sign_skill.mjs `skillDoc` made with a throwaway key (Dec 28,
    /// 2026): a signed file for BODY, then its withdrawal. Both sides must agree on the format.
    const SIGNER_PUBLIC: &str = "cRUaULteqQtsC2AoN2f1GNxbFsQ+j7dLJlVhy6SF2rs=";
    const SIGNER_FILE: &str = r#"{"manifest":"{\"format\":2,\"name\":\"terraria\",\"version\":7,\"serial\":7,\"min_panoram\":\"0.5.2\",\"files\":[{\"name\":\"model.bin\",\"size\":30,\"sha256\":\"ebfadf336878b5bfe20fcde8b0ae9e9a67778ea935d486c499dbd92f4c90c7c2\"}],\"revoked\":[3]}","signature":"s1:oVDbhMnCv/cY1K72BFh2h/X9GESYQGssXs3nEKd73JFTVwidezjnU1VrqXFPn2ttXeyDQm94KthYt6KTaUSdDQ=="}"#;
    const SIGNER_WITHDRAWN: &str = r#"{"manifest":"{\"format\":2,\"name\":\"terraria\",\"version\":8,\"serial\":8,\"min_panoram\":\"0.5.2\",\"files\":[],\"revoked\":[3,7],\"withdrawn\":true}","signature":"s1:5xNnSOjetx1ieHC3wX8+pXl1w5vBcCyLHObkXxI2JvIDWeT9Yk+/u4PXHz019DwHibZv9uYjtPycfsfl5Eb4Cg=="}"#;

    #[test]
    fn the_skill_signers_documents_are_taken() {
        let keys = skill_keys(SIGNER_PUBLIC);
        let kind = named(&SKILLS, "terraria").unwrap();
        let Ok(Plan::Get(m)) = accept(SIGNER_FILE.as_bytes(), &keys, &kind, &Entry::default(), "0.5.2") else { panic!("refused") };
        assert_eq!((m.version, m.serial, m.revoked.clone()), (7, 7, vec![3]));
        assert_eq!(m.files[0].sha256, crate::fetch::hex(&Sha256::digest(BODY)));
        let after = Entry { serial: 7, ..Entry::default() };
        assert!(matches!(accept(SIGNER_WITHDRAWN.as_bytes(), &keys, &kind, &after, "0.5.2"), Ok(Plan::Withdraw(w)) if w.revoked == vec![3, 7]));
    }

    /// The permissions file (permissions.rs) is a data item: signed in the data group's domain it's
    /// taken; signed for any other group it isn't.
    #[test]
    fn the_permissions_file_is_a_data_item() {
        let (k, public) = key(7);
        let kind = named(&DATA, crate::packs::PERMISSIONS).unwrap();
        let m = serde_json::json!({ "format": 2, "name": "permissions", "version": 1, "serial": 1, "min_panoram": "0.5.8",
            "files": [{ "name": "permissions.json", "size": 227, "sha256": "a".repeat(64) }], "revoked": [] });
        assert!(matches!(accept(&skill_doc(&k, DATA.domain, &m), &skill_keys(&public), &kind, &Entry::default(), "0.5.12").unwrap(), Plan::Get(_)));
        for other in [WIDGETS.domain, SKILLS.domain, DOMAIN] {
            assert!(accept(&skill_doc(&k, other, &m), &skill_keys(&public), &kind, &Entry::default(), "0.5.12").is_err(), "{other:?}");
        }
        assert!(crate::packs::all().iter().any(|(g, n)| g.name == DATA.name && n == crate::packs::PERMISSIONS), "fetched on the update path's events");
    }

    /// The maths reader is checked only once this computer has it, and an update lists only its files.
    #[test]
    fn the_maths_reader_is_a_model_fetched_on_first_use() {
        assert!(KINDS.iter().any(|k| same(k, &MATHS_READER)));
        assert!(!here(&MATHS_READER), "never checked in tests, nor where it was never fetched");
        let Files::Only(files) = MATHS_READER.files else { panic!("fixed files") };
        assert_eq!(files, &[crate::maths_reader::WEIGHTS, crate::maths_reader::TOKENIZER, crate::maths_reader::LICENCE]);
        let (k, public) = key(3);
        let m = |name: &str, version: u64| serde_json::json!({ "format": 1, "model": "maths-reader", "version": version, "serial": 1, "min_panoram": "0.5.0",
            "files": [{ "name": name, "size": 10, "sha256": "b".repeat(64) }] });
        let keys = keys(&public);
        assert!(accept(&doc(&k, "m2", &m("maths-reader.safetensors", 2)), &keys, &MATHS_READER, &Entry::default(), "0.5.12").is_ok());
        assert!(accept(&doc(&k, "m2", &m("maths-reader.safetensors", 1)), &keys, &MATHS_READER, &Entry::default(), "0.5.12").is_err(), "version 1 is the fetched one");
        assert!(accept(&doc(&k, "m2", &m("other.bin", 2)), &keys, &MATHS_READER, &Entry::default(), "0.5.12").is_err());
    }

    fn widget_manifest(serial: u64, files: &[&str]) -> serde_json::Value {
        let sha = crate::fetch::hex(&Sha256::digest(BODY));
        let files: Vec<serde_json::Value> = files.iter().map(|f| serde_json::json!({ "name": f, "size": BODY.len(), "sha256": sha })).collect();
        serde_json::json!({ "format": 2, "name": "sketch", "version": serial, "serial": serial, "min_panoram": "0.5.0", "files": files })
    }

    #[test]
    fn a_widget_lists_its_own_plain_files() {
        let (k, public) = key(6);
        let keys = skill_keys(&public);
        let kind = named(&WIDGETS, "sketch").unwrap();
        let e = Entry::default();
        let ok = widget_manifest(1, &["manifest.json", "w.wasm", "paper.bin"]);
        assert!(matches!(accept(&skill_doc(&k, WIDGETS.domain, &ok), &keys, &kind, &e, "0.5.3"), Ok(Plan::Get(_))));
        // A skill's signature isn't a widget's.
        assert!(accept(&skill_doc(&k, SKILLS.domain, &ok), &keys, &kind, &e, "0.5.3").is_err());
        for bad in [&["../evil.dll"][..], &["a/b.bin"], &[".hidden"], &["W.wasm"], &["a.bin", "a.bin"]] {
            assert!(accept(&skill_doc(&k, WIDGETS.domain, &widget_manifest(1, bad)), &keys, &kind, &e, "0.5.3").is_err(), "{bad:?}");
        }
        let many: Vec<String> = (0..65).map(|i| format!("f{i}.bin")).collect();
        let many: Vec<&str> = many.iter().map(String::as_str).collect();
        assert!(accept(&skill_doc(&k, WIDGETS.domain, &widget_manifest(1, &many)), &keys, &kind, &e, "0.5.3").is_err());
    }

    /// A new version replaces the old folder at its safe point; the widget's saved state beside the
    /// versions stays.
    #[test]
    fn tidying_keeps_a_widgets_saved_state() {
        let (k, public) = key(7);
        let keys = skill_keys(&public);
        let root = temp();
        let s = Store::open(root.clone(), not_playing);
        let kind = named(&WIDGETS, "sketch").unwrap();
        let fake = Fake::new(skill_doc(&k, WIDGETS.domain, &widget_manifest(1, &["manifest.json", "w.wasm"])));
        assert!(s.check(&kind, &fake, &keys, "0.5.3").unwrap());
        assert!(s.take(&kind));
        let saved = root.join("widgets").join("sketch").join("saved.bin");
        std::fs::write(&saved, b"a game in progress").unwrap();
        *fake.doc.lock().unwrap() = Some(skill_doc(&k, WIDGETS.domain, &widget_manifest(2, &["manifest.json", "w.wasm"])));
        assert!(s.check(&kind, &fake, &keys, "0.5.3").unwrap());
        assert!(s.take(&kind));
        s.tidy(&kind);
        assert!(!root.join("widgets").join("sketch").join("1").exists());
        assert!(root.join("widgets").join("sketch").join("2").join("w.wasm").exists());
        assert!(saved.exists());
        // Forgotten (its item removed): no record, nothing checked again.
        s.forget(&kind).unwrap();
        assert!(!s.knows(&kind));
        assert!(s.named_here().is_empty());
        let _ = std::fs::remove_dir_all(root);
    }

    /// Documents scripts/sign-widget.mjs made with a test-only key (32 bytes of 7; Dec 28, 2026):
    /// a widget's three files, then its withdrawal. Both sides must agree on the format.
    const WIDGET_SIGNER_PUBLIC: &str = "6kpsY+KcUgq+9VB7Ey7F+ZVHdq6+vnuSQh7qaRRG0iw=";
    const WIDGET_SIGNER_FILE: &str = r#"{"manifest":"{\"format\":2,\"name\":\"fixture\",\"version\":4,\"serial\":4,\"min_panoram\":\"0.5.2\",\"files\":[{\"name\":\"manifest.json\",\"size\":332,\"sha256\":\"b5b615e049754c8b6754c087c2f1ec860d5bca4f2076ae0ebe38fcbb3694b376\"},{\"name\":\"w.wasm\",\"size\":30,\"sha256\":\"ebfadf336878b5bfe20fcde8b0ae9e9a67778ea935d486c499dbd92f4c90c7c2\"},{\"name\":\"paper.bin\",\"size\":5,\"sha256\":\"382635c9325bf3273d195ff1b8a44e5b11afd7d97addeb8863ea35feb98c1a07\"}],\"revoked\":[]}","signature":"test:t+cyEYfnuT6Twy6Pn9yplFDLvsrZg4ixdFJGP2MqP62Wy1Z2UEjHhtJ7LONVyLSZRGRIfF5xQ+D7MgU9gRIPAA=="}"#;
    const WIDGET_SIGNER_WITHDRAWN: &str = r#"{"manifest":"{\"format\":2,\"name\":\"fixture\",\"version\":5,\"serial\":5,\"min_panoram\":\"0.5.2\",\"files\":[],\"revoked\":[4],\"withdrawn\":true}","signature":"test:Wi0V+ackHibDbFCqqfojemTfr3HjtLIqGv6FxzZcftrQpiFZ4AtUXA9guM/RaM6+l0OBURSGwQD2YBoWGd99DA=="}"#;

    #[test]
    fn the_widget_signers_documents_are_taken() {
        let keys = vec![("test", WIDGET_SIGNER_PUBLIC)];
        let kind = named(&WIDGETS, "fixture").unwrap();
        let Ok(Plan::Get(m)) = accept(WIDGET_SIGNER_FILE.as_bytes(), &keys, &kind, &Entry::default(), "0.5.2") else { panic!("refused") };
        let names: Vec<&str> = m.files.iter().map(|f| f.name.as_str()).collect();
        assert_eq!((m.serial, names), (4, vec!["manifest.json", "w.wasm", "paper.bin"]));
        let after = Entry { serial: 4, ..Entry::default() };
        assert!(matches!(accept(WIDGET_SIGNER_WITHDRAWN.as_bytes(), &keys, &kind, &after, "0.5.2"), Ok(Plan::Withdraw(w)) if w.revoked == vec![4]));
        // The real key list doesn't hold the test key.
        assert!(accept(WIDGET_SIGNER_FILE.as_bytes(), WIDGETS.keys, &kind, &Entry::default(), "0.5.2").is_err());
    }
}

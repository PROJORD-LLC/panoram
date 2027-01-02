//! One list of everything Panoram adds beyond its own install (owner, Dec 23, 2026: "I don't
//! want items to stray"): downloaded widgets, connectors (Ad Skipper and Home devices too),
//! downloaded models, languages and asset packs.
//!
//! - **A manifest per item** (`items.json`): every file and folder it has in Panoram's data folder,
//!   every record it has in a shared file (`connectors.json#notion`), every secret (a sign-in, a
//!   device key) and every Projord account entry. Code that writes for an item gets the path from
//!   [`path`], which records it first, so nothing is written outside a manifest.
//! - **One way to remove any kind** ([`remove`]): marked as being removed, then the item's own
//!   code undoes what lives outside its files (a connector disconnects in the account and deletes
//!   its sign-in, a widget on screen closes), then every file and folder in its manifest is
//!   deleted and checked gone. A removal cut short finishes at the next start ([`start`]).
//! - **A sweep at start**, in the background ([`sweep_in`]): an entry in the data folder that no
//!   item and not Panoram itself owns ([`PANORAM_OWNS`]) is removed. Inside `widgets/`, a folder
//!   no item owns goes too. Inside `models/` nothing is swept: Panoram owns that folder.
//! - **Adopting** what an earlier version left ([`adopt_in`]): the first time, connections,
//!   Projord's own connectors that are on, Home devices, downloaded widgets, languages and the
//!   free model become items, so the sweep never takes them.
//!
//! Some items are part of Panoram (Pano's voice, hearing, Projord's built-in connectors such as
//! Projord and Home): listed, never removed. A connector made later (Clock, sound search, flight
//! status) shows here by being in connectors' `ALWAYS_ON` (part of Panoram), `MADE` (turned off
//! when removed) or the connected list.

use anyhow::{anyhow, bail, Result};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::sync::Mutex;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    Widget,
    Connector,
    Model,
    Language,
    Pack,
}

impl Kind {
    /// The word for it, as Pano says it.
    pub fn word(self) -> &'static str {
        match self {
            Kind::Widget => "widget",
            Kind::Connector => "connector",
            Kind::Model => "model",
            Kind::Language => "language",
            Kind::Pack => "download",
        }
    }
}

/// One item and everything it has.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Item {
    /// `<kind>:<name>`, such as `widget:sketch` or `connector:notion`.
    pub id: String,
    pub kind: Kind,
    /// Its name as Pano says it.
    pub name: String,
    /// Files and folders in the data folder, relative to it, with `/`.
    #[serde(default)]
    pub paths: Vec<String>,
    /// Records in a shared file: `<file>#<key>`.
    #[serde(default)]
    pub entries: Vec<String>,
    /// Secrets on this computer (sign-ins, device keys), by name.
    #[serde(default)]
    pub secrets: Vec<String>,
    /// Entries in the Projord account (a connection kept there).
    #[serde(default)]
    pub account: Vec<String>,
    /// Part of Panoram: listed, never removed.
    #[serde(default)]
    pub part_of_panoram: bool,
    /// Being removed: a removal cut short finishes at the next start.
    #[serde(default)]
    pub removing: bool,
    /// Permissions that need the person's yes (permissions.rs: "Can interrupt"), with their state:
    /// kept here so removing the item takes them with it.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub permissions: Vec<Grant>,
}

/// One permission's state for an item: `allowed` or `turned-off` (permissions.rs `STATES`; an
/// item with no entry hasn't been asked).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Grant {
    pub id: String,
    pub state: String,
    /// When it was answered, in seconds since 1970.
    pub at: u64,
}

impl Item {
    fn new(id: &str, kind: Kind, name: &str) -> Item {
        Item { id: id.into(), kind, name: name.into(), paths: vec![], entries: vec![], secrets: vec![], account: vec![], part_of_panoram: false, removing: false, permissions: vec![] }
    }
}

/// What Panoram itself keeps at the top of its data folder: never swept. Every name Panoram
/// writes there is here (a test reads the code for them); the owner's keep-list (models,
/// onnxruntime, logs, tester.json, training) is part of it.
pub const PANORAM_OWNS: &[&str] = &[
    "items.json", "items.json.new", "models", "onnxruntime", "logs", "tester.json", "training", "config.json", "config.with-keys.json", "panoram.log", "update.log",
    "update", "update-installed-tag", "widgets", "voiceprint.json", "test-wake", "start-menu-shortcut", "skills",
    "said-own-sound-only", "profile.json", "place.json", "panoram.sock", "overlay", "notes.json", "made.json", "jobs", "tasks", "icons", "home.json",
    "home-network-notice", "forget.json", "counted.json", "corrections.json", "tone.json", "connectors.json", "connections-in-account.json",
    "settings-in-account.json", "trusted-servers.json", "bar.json", "backups", "agreement-seal.key", "agreement-pending.json", "catalog-descriptions.json", "heard-fixes.json", "lessons", "interrupts", "interrupts-revoke-all",
    "safe-listening.json", "own_words.json", "pauses.json", "THIRD-PARTY-NOTICES.txt", "THIRD-PARTY-NOTICES.txt.new", ".download-code", "download-code-used", "accounts-before.json",
];

/// What Panoram itself keeps inside `widgets/` (not any one widget's): nothing since widgets came
/// through the update path (Dec 28, 2026), so the old revocation list and versions file are swept.
const WIDGETS_OWN: &[&str] = &[];

/// Folders swept inside, besides the top: only items live there.
const SWEPT_INSIDE: &[&str] = &["widgets", "interrupts"];

static LOCK: Mutex<()> = Mutex::new(());

fn root() -> PathBuf {
    crate::config::app_dir()
}

fn list_file(root: &Path) -> PathBuf {
    root.join("items.json")
}

/// The list; None when it can't be read (then nothing is swept).
fn load(root: &Path) -> Option<Vec<Item>> {
    match std::fs::read(list_file(root)) {
        Ok(b) => serde_json::from_slice(&b).ok(),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Some(vec![]),
        Err(_) => None,
    }
}

/// Written whole, then moved into place, so a crash never leaves half a list.
fn save(root: &Path, items: &[Item]) -> Result<()> {
    std::fs::create_dir_all(root)?;
    let new = root.join("items.json.new");
    std::fs::write(&new, serde_json::to_vec_pretty(items)?)?;
    std::fs::rename(&new, list_file(root))?;
    Ok(())
}

fn change<T>(root: &Path, f: impl FnOnce(&mut Vec<Item>) -> T) -> Result<T> {
    let _held = LOCK.lock().map_err(|_| anyhow!("the list of items is busy"))?;
    let mut items = load(root).ok_or_else(|| anyhow!("the list of items can't be read"))?;
    let out = f(&mut items);
    save(root, &items)?;
    Ok(out)
}

fn clean(rel: &str) -> Result<String> {
    let rel = rel.replace('\\', "/");
    if rel.is_empty() || rel.starts_with('/') || rel.contains(':') || rel.split('/').any(|p| p.is_empty() || p == "." || p == "..") {
        bail!("{rel} isn't a plain path inside Panoram's folder");
    }
    Ok(rel)
}

/// Records `rel` in the item's manifest (making the item if it's new) and returns where it is.
/// Everything written for an item gets its path here first.
pub fn path_in(root: &Path, id: &str, kind: Kind, name: &str, rel: &str) -> Result<PathBuf> {
    let rel = clean(rel)?;
    change(root, |items| {
        let i = match items.iter().position(|i| i.id == id) {
            Some(i) => i,
            None => {
                items.push(Item::new(id, kind, name));
                items.len() - 1
            }
        };
        let item = &mut items[i];
        item.removing = false;
        if !item.paths.iter().any(|p| *p == rel || rel.starts_with(&format!("{p}/"))) {
            item.paths.push(rel.clone());
        }
    })?;
    Ok(root.join(rel))
}

/// [`path_in`] in Panoram's data folder.
pub fn path(id: &str, kind: Kind, name: &str, rel: &str) -> Result<PathBuf> {
    path_in(&root(), id, kind, name, rel)
}

/// [`note_in`] in Panoram's data folder.
pub fn note(id: &str, kind: Kind, name: &str, f: impl FnOnce(&mut Item)) -> Result<()> {
    note_in(&root(), id, kind, name, f)
}

/// Records what an item has outside its own files (a record in a shared file, a secret, an
/// account entry), making the item if it's new.
pub fn note_in(root: &Path, id: &str, kind: Kind, name: &str, f: impl FnOnce(&mut Item)) -> Result<()> {
    change(root, |items| {
        let i = match items.iter().position(|i| i.id == id) {
            Some(i) => i,
            None => {
                items.push(Item::new(id, kind, name));
                items.len() - 1
            }
        };
        f(&mut items[i]);
        dedupe(&mut items[i]);
    })
}

/// The state of one of an item's permissions: `not-asked`, `allowed` or `turned-off`.
pub fn permission_in(root: &Path, id: &str, permission: &str) -> String {
    load(root)
        .unwrap_or_default()
        .into_iter()
        .find(|i| i.id == id)
        .and_then(|i| i.permissions.into_iter().find(|g| g.id == permission))
        .map_or_else(|| "not-asked".to_string(), |g| g.state)
}

/// Sets one of an item's permissions (`allowed` or `turned-off`), making the item if it's new.
pub fn set_permission_in(root: &Path, id: &str, kind: Kind, name: &str, permission: &str, state: &str) -> Result<()> {
    let at = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs());
    note_in(root, id, kind, name, |i| {
        i.permissions.retain(|g| g.id != permission);
        i.permissions.push(Grant { id: permission.into(), state: state.into(), at });
    })
}

/// Every item with a permission in this state.
pub fn with_permission_in(root: &Path, permission: &str, state: &str) -> Vec<Item> {
    load(root).unwrap_or_default().into_iter().filter(|i| !i.removing && i.permissions.iter().any(|g| g.id == permission && g.state == state)).collect()
}

/// [`set_permission_in`] in Panoram's data folder.
pub fn set_permission(id: &str, kind: Kind, name: &str, permission: &str, state: &str) -> Result<()> {
    set_permission_in(&root(), id, kind, name, permission, state)
}

/// [`with_permission_in`] in Panoram's data folder.
pub fn with_permission(permission: &str, state: &str) -> Vec<Item> {
    with_permission_in(&root(), permission, state)
}

fn dedupe(i: &mut Item) {
    for v in [&mut i.paths, &mut i.entries, &mut i.secrets, &mut i.account] {
        let mut seen = std::collections::HashSet::new();
        v.retain(|x| seen.insert(x.clone()));
    }
}

/// Bytes a file or folder takes (links aren't followed).
pub fn size_of(p: &Path) -> u64 {
    let Ok(m) = std::fs::symlink_metadata(p) else { return 0 };
    if m.is_dir() {
        std::fs::read_dir(p).map(|d| d.flatten().map(|e| size_of(&e.path())).sum()).unwrap_or(0)
    } else {
        m.len()
    }
}

/// Every item with the space it takes.
pub fn list_in(root: &Path) -> Vec<(Item, u64)> {
    let items = load(root).unwrap_or_default();
    items.into_iter().map(|i| {
        let size = i.paths.iter().map(|p| size_of(&root.join(p))).sum();
        (i, size)
    }).collect()
}

fn delete(p: &Path) -> std::io::Result<()> {
    match std::fs::symlink_metadata(p) {
        Ok(m) if m.is_dir() => std::fs::remove_dir_all(p),
        Ok(_) => std::fs::remove_file(p),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(e),
    }
}

/// What an item's own code undoes outside its files: given the item, it disconnects, closes or
/// deletes secrets, and must do nothing harmful when run twice.
pub type Undo<'a> = &'a dyn Fn(&Item) -> Result<()>;

/// Removes an item: marked first, then `undo`, then every file and folder in its manifest,
/// checked gone. Returns the bytes freed.
pub fn remove_in(root: &Path, id: &str, undo: Undo) -> Result<u64> {
    let item = change(root, |items| {
        let i = items.iter_mut().find(|i| i.id == id)?;
        if !i.part_of_panoram {
            i.removing = true;
        }
        Some(i.clone())
    })?
    .ok_or_else(|| anyhow!("nothing called {id} is installed"))?;
    if item.part_of_panoram {
        bail!("{} is part of Panoram", item.name);
    }
    let freed: u64 = item.paths.iter().map(|p| size_of(&root.join(p))).sum();
    undo(&item)?;
    let mut left = vec![];
    for p in &item.paths {
        let at = root.join(clean(p)?);
        let _ = delete(&at);
        if std::fs::symlink_metadata(&at).is_ok() {
            left.push(p.clone());
        }
    }
    if !left.is_empty() {
        bail!("{} is still there; it's removed at the next start", left.join(", "));
    }
    change(root, |items| items.retain(|i| i.id != id))?;
    crate::logs::append("items", &format!("removed {} ({} bytes)", item.id, freed));
    Ok(freed)
}

/// Items earlier versions installed whose feature this version no longer has, each with the folder
/// it kept its files in: the built-in games' sound packs, and the free model on this computer with
/// the engine that ran it (all removed Dec 25, 2026). Removed at start with their files, listed
/// as an item or not. The free model's folder is found by what it holds ([`free_model_folder`]).
const RETIRED: &[(&str, &str)] = &[
    ("pack:solitaire", "widgets/solitaire"),
    ("pack:pool", "widgets/pool"),
    ("model:free", ""),
    ("model:engine", "models/llama.cpp"),
];

/// The retired free model's folder, when an earlier version left it with no item for it: a folder
/// in `models/` that no item owns and that holds a model's image part (`mmproj-*.gguf`, finished
/// or partly downloaded). This version runs no model with one.
fn free_model_folder(root: &Path, items: &[Item]) -> Option<String> {
    for e in std::fs::read_dir(root.join("models")).into_iter().flatten().flatten() {
        let rel = format!("models/{}", e.file_name().to_string_lossy());
        let owned = items.iter().any(|i| i.paths.iter().any(|p| *p == rel || p.starts_with(&format!("{rel}/"))));
        if owned || !e.file_type().is_ok_and(|t| t.is_dir()) {
            continue;
        }
        let image_part = std::fs::read_dir(e.path()).into_iter().flatten().flatten().any(|f| {
            let name = f.file_name().to_string_lossy().to_ascii_lowercase();
            name.starts_with("mmproj-") && name.contains(".gguf")
        });
        if image_part {
            return Some(rel);
        }
    }
    None
}

/// Removes the [`RETIRED`] items and folders that are still here. Returns the ids removed.
pub fn retire_in(root: &Path) -> Vec<String> {
    // The engine was part of Panoram; retired, it's removed like any item.
    let _ = change(root, |items| {
        for i in items.iter_mut().filter(|i| RETIRED.iter().any(|(id, _)| *id == i.id)) {
            i.part_of_panoram = false;
        }
    });
    let have = load(root).unwrap_or_default();
    let mut gone = vec![];
    for (id, folder) in RETIRED {
        let removed = if have.iter().any(|i| i.id == *id) {
            remove_in(root, id, &undo).is_ok()
        } else {
            let folder = if folder.is_empty() { free_model_folder(root, &have) } else { Some(folder.to_string()) };
            folder.is_some_and(|f| {
                let at = root.join(f);
                std::fs::symlink_metadata(&at).is_ok() && delete(&at).is_ok()
            })
        };
        if removed {
            gone.push(id.to_string());
        }
    }
    gone
}

/// Finishes removals cut short. Returns the ids finished.
pub fn resume_in(root: &Path, undo: Undo) -> Vec<String> {
    let waiting: Vec<String> = load(root).unwrap_or_default().into_iter().filter(|i| i.removing).map(|i| i.id).collect();
    waiting.into_iter().filter(|id| remove_in(root, id, undo).is_ok()).collect()
}

/// Removes what no item and not Panoram itself owns, at the top of the data folder and inside
/// [`SWEPT_INSIDE`]. Never runs when the list can't be read, or when the folder isn't Panoram's.
/// Returns what it removed, relative to the folder.
pub fn sweep_in(root: &Path) -> Vec<String> {
    let looks_ours = root.file_name().and_then(|n| n.to_str()).is_some_and(|n| n.starts_with("Panoram") || n.starts_with("panoram"));
    let Some(items) = load(root) else { return vec![] };
    if !looks_ours || !list_file(root).exists() {
        return vec![];
    }
    let owned = |rel: &str| items.iter().any(|i| i.paths.iter().any(|p| p == rel || p.starts_with(&format!("{rel}/")) || rel.starts_with(&format!("{p}/"))));
    let mut gone = vec![];
    let mut sweep = |dir: &Path, prefix: &str, keep: &[&str]| {
        let Ok(rd) = std::fs::read_dir(dir) else { return };
        for e in rd.flatten() {
            let name = e.file_name().to_string_lossy().to_string();
            let rel = if prefix.is_empty() { name.clone() } else { format!("{prefix}/{name}") };
            if keep.contains(&name.as_str()) || owned(&rel) {
                continue;
            }
            if delete(&e.path()).is_ok() {
                gone.push(rel);
            }
        }
    };
    sweep(root, "", PANORAM_OWNS);
    for d in SWEPT_INSIDE {
        let keep: &[&str] = if *d == "widgets" { WIDGETS_OWN } else { &[] };
        sweep(&root.join(d), d, keep);
    }
    if !gone.is_empty() {
        crate::logs::append("items", &format!("swept {}", gone.join(", ")));
    }
    gone
}

// --- Known leftovers of earlier versions ------------------------------------------------------------

/// The ONNX Runtime a developer build unpacks (skill.rs `reference`); a test keeps it in step.
const ORT_VERSION: &str = "1.24.4-directml-1.15.4";

/// Removes what earlier versions left inside folders Panoram owns, where the code shows it's
/// unused: overlay libraries other than this version's (one a game still has loaded can't be
/// deleted and goes at a later start), ONNX Runtime versions other than this one, and
/// `models/pronounce` once `models/voice` has each of its files at the same size, and voice files
/// once the file that replaced each is there (voices.rs `REPLACED`). `whisper-base.en`
/// is whisper.rs's to remove: it's heard with until its replacement is checked. Returns what it
/// removed.
pub fn leftovers_in(root: &Path, overlay: Option<&str>) -> Vec<String> {
    let mut gone = vec![];
    for e in std::fs::read_dir(root.join("overlay")).into_iter().flatten().flatten() {
        let name = e.file_name().to_string_lossy().to_string();
        let old = name.starts_with("panoram-overlay-") && overlay != Some(name.as_str());
        if old && delete(&e.path()).is_ok() {
            gone.push(format!("overlay/{name}"));
        }
    }
    let ort = root.join("onnxruntime");
    if ort.join(ORT_VERSION).is_dir() {
        for e in std::fs::read_dir(&ort).into_iter().flatten().flatten() {
            let name = e.file_name().to_string_lossy().to_string();
            if name != ORT_VERSION && e.path().is_dir() && delete(&e.path()).is_ok() {
                gone.push(format!("onnxruntime/{name}"));
            }
        }
    }
    let (old, voice) = (root.join("models/pronounce"), root.join("models/voice"));
    let copied = std::fs::read_dir(&old).ok().is_some_and(|rd| {
        rd.flatten().all(|e| e.path().is_file() && std::fs::metadata(voice.join(e.file_name())).is_ok_and(|m| Some(m.len()) == e.metadata().ok().map(|o| o.len())))
    });
    if copied && delete(&old).is_ok() {
        gone.push("models/pronounce".into());
    }
    // Voice files a newer one replaced (voices::REPLACED), once the newer one is here.
    let packs = crate::voices::PACKS.iter().map(|(c, _)| format!("models/voice/{c}"));
    for rel in std::iter::once("models/voice".to_string()).chain(packs) {
        for (new, old) in crate::voices::REPLACED {
            let (n, o) = (root.join(&rel).join(new), root.join(&rel).join(old));
            if n.is_file() && o.is_file() && delete(&o).is_ok() {
                gone.push(format!("{rel}/{old}"));
            }
        }
    }
    if !gone.is_empty() {
        crate::logs::append("items", &format!("removed what earlier versions left: {}", gone.join(", ")));
    }
    gone
}

/// A size in gigabytes, to one decimal.
fn gb(bytes: u64) -> String {
    format!("{:.1} GB", bytes as f64 / 1e9)
}

// --- Adopting what earlier versions left ---------------------------------------------------------

/// Optional downloads in `models/`, by folder: (folder, id, kind, name, part of Panoram).
const MODELS: &[(&str, &str, Kind, &str, bool)] = &[
    ("models/voice", "model:voice", Kind::Model, "Pano's voice", true),
    ("models/whisper-base", "model:hearing", Kind::Model, "Pano's hearing", true),
];

/// The first time (no list yet): what an earlier version left becomes items, so nothing that's
/// in use is swept. Reads the files directly, so it works on any copy of a data folder. Returns
/// the ids adopted.
pub fn adopt_in(root: &Path) -> Result<Vec<String>> {
    if list_file(root).exists() {
        return Ok(vec![]);
    }
    let mut items: Vec<Item> = vec![];
    let mut add = |mut i: Item| {
        dedupe(&mut i);
        items.push(i);
    };
    let read = |f: &str| -> Option<serde_json::Value> { serde_json::from_slice(&std::fs::read(root.join(f)).ok()?).ok() };
    // Connections (connectors.json), each with its sign-in, and the account's copy where kept.
    let in_account = read("connections-in-account.json");
    for c in read("connectors.json").and_then(|v| v.as_array().cloned()).unwrap_or_default() {
        let (Some(id), name) = (c["id"].as_str(), c["name"].as_str().unwrap_or("")) else { continue };
        let mut i = Item::new(&format!("connector:{id}"), Kind::Connector, if name.is_empty() { id } else { name });
        i.entries.push(format!("connectors.json#{id}"));
        i.secrets.push(format!("sign-in:{id}"));
        let key = crate::icons::connection_key(id);
        i.paths.extend([format!("icons/{key}.png"), format!("icons/{key}.none")]);
        if in_account.as_ref().is_some_and(|a| a.to_string().contains(&format!("\"{id}\""))) {
            i.account.push(format!("connection:{id}"));
        }
        add(i);
    }
    // Projord's own connectors that are on (Ad Skipper).
    for id in read("made.json").and_then(|v| v.as_array().cloned()).unwrap_or_default() {
        let Some(id) = id.as_str() else { continue };
        let mut i = Item::new(&format!("connector:{id}"), Kind::Connector, id);
        i.entries.push(format!("made.json#{id}"));
        add(i);
    }
    // Home devices, each with its key.
    for d in read("home.json").and_then(|v| v.as_array().cloned()).unwrap_or_default() {
        let (Some(id), Some(name)) = (d["id"].as_str(), d["name"].as_str()) else { continue };
        let mut i = Item::new(&format!("connector:home/{id}"), Kind::Connector, name);
        i.entries.push(format!("home.json#{id}"));
        i.secrets.push(format!("device-key:{id}"));
        add(i);
    }
    // Downloaded widgets: a folder each in widgets/.
    for e in std::fs::read_dir(root.join("widgets")).into_iter().flatten().flatten() {
        let name = e.file_name().to_string_lossy().to_string();
        if e.path().is_dir() {
            let mut i = Item::new(&format!("widget:{name}"), Kind::Widget, &name);
            i.paths.push(format!("widgets/{name}"));
            add(i);
        }
    }
    // Languages Pano speaks beyond English: a folder each in models/voice/.
    for (code, _) in crate::voices::PACKS {
        let rel = format!("models/voice/{code}");
        if root.join(&rel).is_dir() {
            let mut i = Item::new(&format!("language:{code}"), Kind::Language, code);
            i.paths.push(rel);
            add(i);
        }
    }
    for (folder, id, kind, name, core) in MODELS {
        if root.join(folder).exists() {
            let mut i = Item::new(id, *kind, name);
            i.paths.push(folder.to_string());
            i.part_of_panoram = *core;
            add(i);
        }
    }
    let ids = items.iter().map(|i| i.id.clone()).collect();
    let _held = LOCK.lock().map_err(|_| anyhow!("the list of items is busy"))?;
    save(root, &items)?;
    Ok(ids)
}

// --- In Panoram ------------------------------------------------------------------------------------

/// What each kind's own code undoes when one is removed: connectors disconnect (in the account
/// too) and lose their sign-in, a widget on screen closes.
fn undo(item: &Item) -> Result<()> {
    // Its permission to interrupt goes with it: the live key is revoked in the account at once.
    crate::interruptions::on_removed(item);
    match item.kind {
        Kind::Connector => crate::connectors::remove_item(item),
        Kind::Widget => {
            let name = item.id.trim_start_matches("widget:");
            crate::widgets::addon::close_named(name);
            // The update path forgets it, so no check brings it back.
            crate::updates::forget_widget(name);
            Ok(())
        }
        _ => Ok(()),
    }
}

/// At start, in the background: adopt (the first time), finish removals cut short, sweep.
pub fn start() {
    let _ = std::thread::Builder::new().name("items".into()).spawn(|| {
        let root = root();
        if let Err(e) = adopt_in(&root) {
            crate::logs::append("items", &format!("couldn't make the list: {e:#}"));
            return;
        }
        sync_connectors(&root);
        resume_in(&root, &undo);
        retire_in(&root);
        sweep_in(&root);
        leftovers_in(&root, crate::ingame::dll_name().as_deref());
    });
}

/// Connections made or dropped by the connector's own flow ("disconnect Notion") are kept in step
/// with the list: a new one becomes an item, and one gone takes its own files with it.
pub fn sync_connectors(root: &Path) {
    let have = crate::connectors::item_records();
    let built_in = crate::connectors::built_in_items();
    let gone = change(root, |items| {
        // Built-in connectors: a clear place in the list, as part of Panoram.
        for (id, name) in &built_in {
            if !items.iter().any(|i| i.id == *id) {
                let mut i = Item::new(id, Kind::Connector, name);
                i.part_of_panoram = true;
                items.push(i);
            }
        }
        let gone: Vec<Item> = items.iter().filter(|i| i.kind == Kind::Connector && !i.removing && !i.part_of_panoram && !have.iter().any(|(id, ..)| *id == i.id)).cloned().collect();
        items.retain(|i| !gone.iter().any(|g| g.id == i.id));
        for (id, name, entries, paths) in &have {
            if !items.iter().any(|i| i.id == *id) {
                let mut i = Item::new(id, Kind::Connector, name);
                i.entries = entries.clone();
                i.paths = paths.clone();
                items.push(i);
            }
        }
        gone
    })
    .unwrap_or_default();
    for g in gone {
        for p in &g.paths {
            if let Ok(p) = clean(p) {
                let _ = delete(&root.join(p));
            }
        }
    }
}

/// Names of things built into Panoram that people may ask to remove.
const BUILT_IN: &[&str] = &["plans", "plans list", "list", "wallet", "wallet card", "card", "player", "checkout", "flight", "flight card", "projord", "home", "clock", "alarm", "alarms", "timer", "timers"];

/// Finds an item by what was said: its name or id, ignoring case.
fn find<'a>(items: &'a [(Item, u64)], said: &str) -> Option<&'a (Item, u64)> {
    let s = said.trim().to_lowercase();
    let s = s.trim_start_matches("the ").trim_end_matches(" widget").trim_end_matches(" game").trim_end_matches(" connector").to_string();
    items.iter().find(|(i, _)| i.name.to_lowercase() == s || i.id.to_lowercase() == s || i.id.rsplit(':').next().is_some_and(|n| n.to_lowercase() == s))
        .or_else(|| items.iter().find(|(i, _)| s.len() >= 3 && i.name.to_lowercase().contains(&s)))
}

pub const LIST_TOOL: &str = "installed_list";
pub const REMOVE_TOOL: &str = "installed_remove";

/// Until the open model's description is approved (projord-ai `training/describe`), a tool goes
/// with this mark: descriptions steer the model, so they aren't written here.
pub const UNWRITTEN: &str = "(description not written yet)";

pub fn tools() -> Vec<(&'static str, String, serde_json::Value)> {
    vec![
        (LIST_TOOL, UNWRITTEN.into(), serde_json::json!({ "type": "object", "properties": {} })),
        (REMOVE_TOOL, UNWRITTEN.into(), serde_json::json!({ "type": "object", "properties": { "name": { "type": "string" } }, "required": ["name"] })),
    ]
}

/// The list for the main model: each item's name, kind and size, as data.
pub fn for_model() -> String {
    let root = root();
    sync_connectors(&root);
    let items = list_in(&root);
    if items.is_empty() {
        return "Nothing is installed beyond Panoram itself.".into();
    }
    items
        .iter()
        .filter(|(i, _)| !i.removing)
        .map(|(i, size)| {
            let part = if i.part_of_panoram { ", part of Panoram" } else { "" };
            let size = if *size > 0 { format!(", {}", gb(*size)) } else { String::new() };
            let perms = permissions_line(i);
            format!("- {} ({}{size}{part}){perms}", i.name, i.kind.word())
        })
        .collect::<Vec<_>>()
        .join("\n")
}

/// An item's permissions as data for the main model: each one's name, what it means and, for one
/// that needs a yes, its state. Empty when it has none.
fn permissions_line(i: &Item) -> String {
    let mut out: Vec<String> = vec![];
    let mut seen: Vec<String> = vec![];
    if let Some(a) = crate::permissions::approved(&i.id) {
        for p in a.permissions.iter().map(String::as_str) {
            if let Some(w) = crate::permissions::get(p) {
                let state = i.permissions.iter().find(|g| g.id == p).map_or("not-asked", |g| g.state.as_str());
                let state = if crate::interruptions::never_asks(&i.id) { "allowed" } else { state };
                out.push(format!("{} ({}): {}", w.name, crate::permissions::state_words(state), w.meaning));
                seen.push(p.to_string());
            }
        }
    }
    if i.kind == Kind::Widget {
        for p in crate::widgets::addon::declared_permissions(i.id.trim_start_matches("widget:")) {
            if let (false, Some(w)) = (seen.iter().any(|s| s == p), crate::permissions::get(p)) {
                out.push(format!("{}: {}", w.name, w.meaning));
            }
        }
    }
    if out.is_empty() {
        String::new()
    } else {
        format!(". Permissions: {}", out.join(" "))
    }
}

/// What Pano says instead of removing, when what was named is built in or isn't installed; the
/// item to remove otherwise.
fn pick(items: &[(Item, u64)], said: &str) -> std::result::Result<Item, String> {
    match find(items, said) {
        Some((i, _)) if i.part_of_panoram => Err(format!("{} is part of Panoram, so it can't be removed.", i.name)),
        Some((i, _)) => Ok(i.clone()),
        None => {
            let s = said.trim().to_lowercase();
            let s = s.trim_start_matches("the ");
            if BUILT_IN.iter().any(|b| s.starts_with(b)) {
                Err(format!("{said} is part of Panoram, so it can't be removed."))
            } else {
                Err(format!("Nothing called {said} is installed."))
            }
        }
    }
}

/// Removes what was named, after the user's spoken yes. Returns what Pano says.
pub fn remove_named(said: &str) -> Result<String> {
    let root = root();
    sync_connectors(&root);
    let item = match pick(&list_in(&root), said) {
        Ok(i) => i,
        Err(line) => return Ok(line),
    };
    crate::door::ask_for_call(&format!("Should I remove {}?", item.name), &format!("remove {}", item.name))?;
    match remove_in(&root, &item.id, &undo) {
        Ok(_) => Ok(format!("Okay, {} is removed.", item.name)),
        Err(e) => Err(anyhow!("{} wasn't fully removed: {e:#}", item.name)),
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use std::collections::BTreeMap;

    /// A fresh folder named like Panoram's.
    pub(crate) fn folder() -> PathBuf {
        let d = crate::fetch::tests::temp().join("Panoram");
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    /// Every file under `root` with its bytes, and every folder.
    fn snapshot(root: &Path) -> BTreeMap<String, Option<Vec<u8>>> {
        fn walk(root: &Path, at: &Path, out: &mut BTreeMap<String, Option<Vec<u8>>>) {
            for e in std::fs::read_dir(at).into_iter().flatten().flatten() {
                let rel = e.path().strip_prefix(root).unwrap().to_string_lossy().replace('\\', "/");
                if e.path().is_dir() {
                    out.insert(rel, None);
                    walk(root, &e.path(), out);
                } else {
                    out.insert(rel, Some(std::fs::read(e.path()).unwrap()));
                }
            }
        }
        let mut out = BTreeMap::new();
        walk(root, root, &mut out);
        out
    }

    fn nothing(_: &Item) -> Result<()> {
        Ok(())
    }

    /// Each kind: installed through its manifest, then removed, leaves the data folder byte for
    /// byte as it was (the list file aside, which keeps the other items).
    #[test]
    fn every_kind_installs_then_removes_to_the_same_folder() {
        let root = folder();
        std::fs::write(root.join("config.json"), b"{}").unwrap();
        for d in ["widgets", "icons", "models/voice"] {
            std::fs::create_dir_all(root.join(d)).unwrap();
        }
        save(&root, &[]).unwrap();
        let before = snapshot(&root);
        let kinds = [
            ("widget:sketch", Kind::Widget, "sketch", "widgets/sketch", vec!["1.0.0/w.wasm", "saved.bin"]),
            ("connector:notion", Kind::Connector, "Notion", "icons/notion.png", vec![""]),
            ("model:hearing", Kind::Model, "Pano's hearing", "models/whisper-base", vec!["model.safetensors"]),
            ("language:es", Kind::Language, "es", "models/voice/es", vec!["voices.safetensors"]),
            ("pack:list", Kind::Pack, "list", "widgets/list", vec!["paper.png"]),
        ];
        for (id, kind, name, at, files) in &kinds {
            let base = path_in(&root, id, *kind, name, at).unwrap();
            for f in files {
                let p = if f.is_empty() { base.clone() } else { base.join(f) };
                std::fs::create_dir_all(p.parent().unwrap()).unwrap();
                std::fs::write(&p, b"bytes").unwrap();
            }
            note_in(&root, id, *kind, name, |i| i.entries.push(format!("x.json#{id}"))).unwrap();
            let listed = list_in(&root);
            assert!(listed.iter().any(|(i, size)| i.id == *id && *size == 5 * files.len() as u64), "{id} listed with its size");
            let freed = remove_in(&root, id, &nothing).unwrap();
            assert_eq!(freed, 5 * files.len() as u64);
            assert_eq!(snapshot(&root), before, "{id} left something");
        }
    }

    /// A folder recorded for an item takes everything later written in it, and leaves the
    /// folders it made above it alone only if other things live there.
    #[test]
    fn a_folder_takes_everything_in_it() {
        let root = folder();
        let d = path_in(&root, "widget:sketch", Kind::Widget, "sketch", "widgets/sketch").unwrap();
        std::fs::create_dir_all(d.join("1.0.0")).unwrap();
        std::fs::write(d.join("1.0.0/w.wasm"), b"x").unwrap();
        std::fs::write(d.join("saved.bin"), b"state").unwrap();
        path_in(&root, "widget:sketch", Kind::Widget, "sketch", "widgets/sketch/saved.bin").unwrap();
        assert_eq!(load(&root).unwrap()[0].paths, vec!["widgets/sketch".to_string()], "already inside its folder");
        remove_in(&root, "widget:sketch", &nothing).unwrap();
        assert!(!d.exists());
        assert!(path_in(&root, "widget:sketch", Kind::Widget, "sketch", "../escape").is_err());
        assert!(path_in(&root, "widget:sketch", Kind::Widget, "sketch", "C:/Windows").is_err());
    }

    /// A removal cut short (the undo failing, Panoram ended) stays marked and finishes at the
    /// next start.
    #[test]
    fn an_interrupted_removal_finishes_at_the_next_start() {
        let root = folder();
        let p = path_in(&root, "connector:notion", Kind::Connector, "Notion", "icons/notion.png").unwrap();
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(&p, b"png").unwrap();
        let cut = |_: &Item| -> Result<()> { bail!("Panoram was closed") };
        assert!(remove_in(&root, "connector:notion", &cut).is_err());
        assert!(load(&root).unwrap()[0].removing);
        assert!(p.exists());
        let undone = std::cell::RefCell::new(vec![]);
        let record = |i: &Item| -> Result<()> {
            undone.borrow_mut().push(i.id.clone());
            Ok(())
        };
        assert_eq!(resume_in(&root, &record), vec!["connector:notion".to_string()]);
        assert_eq!(*undone.borrow(), vec!["connector:notion".to_string()], "the account side ran on resume");
        assert!(!p.exists());
        assert!(load(&root).unwrap().is_empty());
    }

    /// Removing a connector runs its own undo (the account's copy and its sign-in), with
    /// everything its manifest lists.
    #[test]
    fn a_connector_is_removed_in_the_account_too() {
        let root = folder();
        note_in(&root, "connector:notion", Kind::Connector, "Notion", |i| {
            i.entries.push("connectors.json#notion".into());
            i.secrets.push("sign-in:notion".into());
            i.account.push("connection:notion".into());
        })
        .unwrap();
        let account = std::cell::RefCell::new(vec!["connection:notion".to_string(), "connection:linear".to_string()]);
        let undo = |i: &Item| -> Result<()> {
            account.borrow_mut().retain(|a| !i.account.contains(a));
            Ok(())
        };
        remove_in(&root, "connector:notion", &undo).unwrap();
        assert_eq!(*account.borrow(), vec!["connection:linear".to_string()]);
    }

    /// Asked to remove something built in (the plans list, the Wallet card, the flight card),
    /// Pano says it's part of Panoram; an installed one is found by its name.
    #[test]
    fn built_ins_are_part_of_panoram() {
        let mut hearing = Item::new("model:hearing", Kind::Model, "Pano's hearing");
        hearing.part_of_panoram = true;
        let items = vec![(Item::new("widget:sketch", Kind::Widget, "sketch"), 10), (hearing, 10)];
        for said in ["the plans list", "Wallet card", "the flight card", "Pano's hearing"] {
            assert!(pick(&items, said).unwrap_err().contains("part of Panoram"), "{said}");
        }
        assert_eq!(pick(&items, "the sketch widget").unwrap().id, "widget:sketch");
        assert!(pick(&items, "other").unwrap_err().contains("Nothing called"));
    }

    #[test]
    fn part_of_panoram_is_never_removed() {
        let root = folder();
        note_in(&root, "model:hearing", Kind::Model, "Pano's hearing", |i| {
            i.paths.push("models/whisper-base".into());
            i.part_of_panoram = true;
        })
        .unwrap();
        std::fs::create_dir_all(root.join("models/whisper-base")).unwrap();
        let e = remove_in(&root, "model:hearing", &nothing).unwrap_err().to_string();
        assert!(e.contains("part of Panoram"), "{e}");
        assert!(root.join("models/whisper-base").exists());
        assert!(!load(&root).unwrap()[0].removing);
    }

    /// The retired games' sound packs and the free model with its engine go at start with their
    /// files, listed as items or not; other items stay.
    #[test]
    fn retired_items_are_removed() {
        let root = folder();
        for (id, kind, name, rel) in [
            ("pack:solitaire", Kind::Pack, "solitaire", "widgets/solitaire"),
            ("pack:list", Kind::Pack, "list", "widgets/list"),
            ("model:engine", Kind::Model, "the model engine", "models/llama.cpp"),
        ] {
            let d = path_in(&root, id, kind, name, rel).unwrap();
            std::fs::create_dir_all(&d).unwrap();
            std::fs::write(d.join("a.bin"), b"x").unwrap();
        }
        change(&root, |items| items.iter_mut().filter(|i| i.id == "model:engine").for_each(|i| i.part_of_panoram = true)).unwrap();
        // The free model's folder, with no item for it, found by its image part; other model
        // folders (one with a single .gguf, like the router's) stay.
        std::fs::create_dir_all(root.join("models/open-4b")).unwrap();
        std::fs::write(root.join("models/open-4b/model.gguf"), b"x").unwrap();
        std::fs::write(root.join("models/open-4b/mmproj-open-4b.gguf.part"), b"x").unwrap();
        std::fs::create_dir_all(root.join("models/router-small")).unwrap();
        std::fs::write(root.join("models/router-small/model.gguf"), b"x").unwrap();
        let mut gone = retire_in(&root);
        gone.sort();
        assert_eq!(gone, vec!["model:engine", "model:free", "pack:solitaire"]);
        for g in ["widgets/solitaire", "models/llama.cpp", "models/open-4b"] {
            assert!(!root.join(g).exists(), "{g}");
        }
        assert!(root.join("widgets/list/a.bin").exists());
        assert!(root.join("models/router-small/model.gguf").exists());
        assert_eq!(load(&root).unwrap().iter().map(|i| i.id.as_str()).collect::<Vec<_>>(), ["pack:list"]);
        assert!(retire_in(&root).is_empty(), "nothing left to do");
    }

    /// The sweep removes what nobody owns, at the top and inside widgets/, and never touches
    /// Panoram's own (the owner's keep-list among it), an item's files or anything in models/.
    #[test]
    fn the_sweep_takes_only_what_nobody_owns() {
        let root = folder();
        for keep in ["models/voice/x.bin", "models/stray.bin", "onnxruntime/ort.dll", "logs/panoram.log", "tester.json", "training/clip.wav", "config.json", "widgets/versions.json"] {
            let p = root.join(keep);
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(p, b"k").unwrap();
        }
        let owned = path_in(&root, "widget:sketch", Kind::Widget, "sketch", "widgets/sketch").unwrap();
        std::fs::create_dir_all(&owned).unwrap();
        std::fs::write(owned.join("w.wasm"), b"w").unwrap();
        std::fs::write(root.join("left-behind.json"), b"x").unwrap();
        std::fs::create_dir_all(root.join("widgets/other")).unwrap();
        std::fs::create_dir_all(root.join("old-cache")).unwrap();
        let mut gone = sweep_in(&root);
        gone.sort();
        // widgets/versions.json was Panoram's own before widgets came through the update path.
        assert_eq!(gone, vec!["left-behind.json", "old-cache", "widgets/other", "widgets/versions.json"]);
        for keep in ["models/voice/x.bin", "models/stray.bin", "onnxruntime/ort.dll", "logs/panoram.log", "tester.json", "training/clip.wav", "config.json", "widgets/sketch/w.wasm", "items.json"] {
            assert!(root.join(keep).exists(), "{keep} was swept");
        }
    }

    /// No sweep without a readable list, or in a folder that isn't Panoram's.
    #[test]
    fn the_sweep_holds_back_when_unsure() {
        let root = folder();
        std::fs::write(root.join("stray"), b"x").unwrap();
        assert!(sweep_in(&root).is_empty(), "no list yet");
        std::fs::write(root.join("items.json"), b"{ not json").unwrap();
        assert!(sweep_in(&root).is_empty(), "a list it can't read");
        let other = crate::fetch::tests::temp().join("Documents");
        std::fs::create_dir_all(&other).unwrap();
        save(&other, &[]).unwrap();
        std::fs::write(other.join("letter.docx"), b"x").unwrap();
        assert!(sweep_in(&other).is_empty(), "not Panoram's folder");
        assert!(other.join("letter.docx").exists());
    }

    /// A copy of a real data folder as an earlier version left it: everything in use is adopted
    /// or Panoram's own, so the first sweep removes nothing.
    #[test]
    fn an_earlier_versions_folder_is_adopted_not_swept() {
        let root = folder();
        let files: &[(&str, &[u8])] = &[
            ("bar.json", b"{}"),
            ("catalog-descriptions.json", b"{}"),
            ("config.json", b"{}"),
            ("counted.json", b"{}"),
            ("notes.json", b"[]"),
            ("place.json", b"{}"),
            ("profile.json", b"{}"),
            ("start-menu-shortcut", b"1"),
            ("tester.json", b"{}"),
            ("agreement-seal.key", b"k"),
            ("agreement-pending.json", b"{}"),
            ("connectors.json", br#"[{"id":"notion","name":"Notion","url":"https://mcp.notion.com/mcp","checked":true}]"#),
            ("connections-in-account.json", br#"["notion"]"#),
            ("made.json", br#"["adskipper"]"#),
            ("home.json", br#"[{"id":"hue-1","name":"Hall lights","brand":"hue"}]"#),
            ("backups/2026-12-23/config.json", b"{}"),
            ("logs/panoram.log", b"x"),
            ("models/voice/kokoro.safetensors", b"x"),
            ("models/voice/es/voices.safetensors", b"x"),
            ("models/whisper-base/model-f16.safetensors", b"x"),
            ("models/whisper-base.en/model.safetensors", b"x"),
            ("models/voiceprint/voiceprint.onnx", b"x"),
            ("models/pronounce/words.txt", b"x"),
            ("models/speech-checks.txt", b"x"),
            ("onnxruntime/onnxruntime.dll", b"x"),
            ("test-wake/a.wav", b"x"),
            ("training/clip.wav", b"x"),
            ("widgets/sketch/1.0.0/w.wasm", b"x"),
            ("widgets/sketch/saved.bin", b"x"),
        ];
        for (f, b) in files {
            let p = root.join(f);
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(p, b).unwrap();
        }
        let before = snapshot(&root);
        let mut ids = adopt_in(&root).unwrap();
        ids.sort();
        assert_eq!(
            ids,
            vec!["connector:adskipper", "connector:home/hue-1", "connector:notion", "language:es", "model:hearing", "model:voice", "widget:sketch"]
        );
        let notion = load(&root).unwrap().into_iter().find(|i| i.id == "connector:notion").unwrap();
        assert_eq!(notion.account, vec!["connection:notion".to_string()]);
        assert_eq!(notion.secrets, vec!["sign-in:notion".to_string()]);
        assert!(sweep_in(&root).is_empty(), "nothing in use swept");
        let mut after = snapshot(&root);
        after.remove("items.json");
        assert_eq!(after, before);
        assert!(adopt_in(&root).unwrap().is_empty(), "only the first time");
    }

    /// Earlier versions' overlay libraries, ONNX Runtimes and pronunciation copy go; this
    /// version's, and a pronunciation folder the voice's doesn't hold yet, stay.
    #[test]
    fn earlier_versions_leftovers_go() {
        let root = folder();
        for (f, b) in [
            ("overlay/panoram-overlay-aaaaaaaaaaaa.dll", &b"old"[..]),
            ("overlay/panoram-overlay-bbbbbbbbbbbb.dll", b"now"),
            ("overlay/panoram-overlay-cccccccccccc.part", b"cut"),
            (&format!("onnxruntime/{ORT_VERSION}/onnxruntime.dll"), b"x"),
            ("onnxruntime/1.20.0-directml-1.15.0/onnxruntime.dll", b"x"),
            ("models/voice/us_gold.json", b"gold"),
            ("models/voice/tagger.bin", b"tagger"),
            ("models/pronounce/us_gold.json", b"gold"),
            ("models/pronounce/tagger.bin", b"tagger"),
            ("models/voice/guess_us.bin", b"old"),
            ("models/voice/guess_us-q8.bin", b"new"),
            ("models/voice/ja/ja.dic", b"old"),
            ("models/voice/ja/ja.dic.gz", b"new"),
            ("models/voice/zh/words.txt", b"old, nothing replaced it yet"),
        ] {
            let p = root.join(f);
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(p, b).unwrap();
        }
        let mut gone = leftovers_in(&root, Some("panoram-overlay-bbbbbbbbbbbb.dll"));
        gone.sort();
        assert_eq!(gone, vec!["models/pronounce", "models/voice/guess_us.bin", "models/voice/ja/ja.dic", "onnxruntime/1.20.0-directml-1.15.0", "overlay/panoram-overlay-aaaaaaaaaaaa.dll", "overlay/panoram-overlay-cccccccccccc.part"]);
        assert!(root.join("models/voice/guess_us-q8.bin").exists() && root.join("models/voice/zh/words.txt").exists());
        assert!(root.join("overlay/panoram-overlay-bbbbbbbbbbbb.dll").exists());
        assert!(root.join(format!("onnxruntime/{ORT_VERSION}")).exists());
        assert!(root.join("models/voice/us_gold.json").exists());
        // A pronunciation file the voice's folder lacks: kept.
        std::fs::create_dir_all(root.join("models/pronounce")).unwrap();
        std::fs::write(root.join("models/pronounce/gb_gold.json"), b"gb").unwrap();
        assert!(leftovers_in(&root, Some("panoram-overlay-bbbbbbbbbbbb.dll")).is_empty());
        assert!(root.join("models/pronounce/gb_gold.json").exists());
        // The runtime this version unpacks is the one named here.
        let skill = std::fs::read_to_string(Path::new(env!("CARGO_MANIFEST_DIR")).join("src/skill.rs")).unwrap();
        assert!(skill.contains(&format!("const VERSION: &str = \"{ORT_VERSION}\";")));
    }

    /// Every name Panoram's code writes at the top of its data folder is in [`PANORAM_OWNS`]:
    /// a new one must be added there (or belong to an item), or the sweep would take it.
    #[test]
    fn every_name_panoram_writes_is_its_own() {
        let src = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
        let lit = regex::Regex::new(r#"(?:app_dir\(\)|config_path\(\)\.with_file_name\()\s*(?:\.join\()?"([^"]+)""#).unwrap();
        let konst = regex::Regex::new(r#"app_dir\(\)\.join\(([A-Z_]+)\)"#).unwrap();
        let mut missing = vec![];
        fn files(d: &Path, out: &mut Vec<PathBuf>) {
            for e in std::fs::read_dir(d).into_iter().flatten().flatten() {
                if e.path().is_dir() {
                    files(&e.path(), out);
                } else if e.path().extension().is_some_and(|x| x == "rs") {
                    out.push(e.path());
                }
            }
        }
        let mut all = vec![];
        files(&src, &mut all);
        for f in all {
            let text = std::fs::read_to_string(&f).unwrap();
            let mut names: Vec<String> = lit.captures_iter(&text).map(|c| c[1].split('/').next().unwrap().to_string()).collect();
            for c in konst.captures_iter(&text) {
                let def = regex::Regex::new(&format!(r#"const {}: &str = "([^"]+)""#, &c[1])).unwrap();
                if let Some(d) = def.captures(&text) {
                    names.push(d[1].to_string());
                }
            }
            for n in names {
                if !PANORAM_OWNS.contains(&n.as_str()) && !missing.contains(&n) {
                    missing.push(format!("{n} ({})", f.file_name().unwrap().to_string_lossy()));
                }
            }
        }
        assert!(missing.is_empty(), "add these to items::PANORAM_OWNS, or write them through an item: {missing:?}");
    }
}

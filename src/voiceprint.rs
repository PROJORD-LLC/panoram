//! "Only answer my voice" (plan part G): an opt-in voice print, off unless the person asks for it.
//!
//! A voice print is 256 numbers worked out from a few sentences the person reads, by a small
//! speaker-recognition model (WeSpeaker's ResNet34, trained on VoxCeleb, CC BY 4.0) running on
//! Panoram's own engine (neural/), on the graphics card or else the processor. Each thing said
//! afterwards gets the same 256 numbers and is compared with the print; a voice that doesn't match
//! is ignored unless it says Pano's name.
//!
//! The print stays in one file on this computer ([`path`]), locked with a key kept in the system's
//! credential store, and is never sent anywhere: not in the log Panoram sends, usage data,
//! Training Program uploads or anything else. Nothing here touches the network except downloading
//! the model. Turning it off deletes the file and its key at once.
//!
//! It's offered only where the law makes it workable: never in a place in [`BLOCKED`], and only
//! when both the computer's own region setting and the place Projord's server saw on a request
//! Panoram made anyway ([`note_place`]) are known.

use crate::config::app_dir;
use crate::lock;
use base64::Engine as _;
use anyhow::{anyhow, bail, Context, Result};
use crossbeam_channel::{Receiver, Sender};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

// ---------------------------------------------------------------------------------------------
// Where it's offered

/// Places where the voice print isn't offered, as (country, region, why). The country is the
/// two-letter ISO code (as Cloudflare and the computer's settings give it); the region is the
/// state or province code (ISO 3166-2 without the country), or "" for the whole country.
///
/// Researched Dec 2026, not reviewed by a lawyer. To change it, change this table: everything
/// else (the check, the tests) follows it.
pub const BLOCKED: &[(&str, &str, &str)] = &[
    // United States: laws on biometric data.
    ("US", "IL", "Illinois BIPA: written release, lawsuits with damages per violation"),
    ("US", "TX", "Texas CUBI"),
    ("US", "WA", "Washington RCW 19.375 and the My Health My Data Act (lawsuits allowed)"),
    ("US", "CO", "Colorado Privacy Act biometric rules (C.R.S. 6-1-1314): published biometric policy, any size of business"),
    // Canada.
    ("CA", "QC", "Quebec Law 25, and biometric databases must be declared to the CAI in advance"),
    // The EU (GDPR special-category data), with its outermost regions that have their own codes.
    ("AT", "", "EU GDPR"), ("BE", "", "EU GDPR"), ("BG", "", "EU GDPR"), ("HR", "", "EU GDPR"),
    ("CY", "", "EU GDPR"), ("CZ", "", "EU GDPR"), ("DK", "", "EU GDPR"), ("EE", "", "EU GDPR"),
    ("FI", "", "EU GDPR"), ("FR", "", "EU GDPR"), ("DE", "", "EU GDPR"), ("GR", "", "EU GDPR"),
    ("HU", "", "EU GDPR"), ("IE", "", "EU GDPR"), ("IT", "", "EU GDPR"), ("LV", "", "EU GDPR"),
    ("LT", "", "EU GDPR"), ("LU", "", "EU GDPR"), ("MT", "", "EU GDPR"), ("NL", "", "EU GDPR"),
    ("PL", "", "EU GDPR"), ("PT", "", "EU GDPR"), ("RO", "", "EU GDPR"), ("SK", "", "EU GDPR"),
    ("SI", "", "EU GDPR"), ("ES", "", "EU GDPR"), ("SE", "", "EU GDPR"),
    ("RE", "", "EU GDPR (Réunion)"), ("GP", "", "EU GDPR (Guadeloupe)"), ("MQ", "", "EU GDPR (Martinique)"),
    ("GF", "", "EU GDPR (French Guiana)"), ("YT", "", "EU GDPR (Mayotte)"), ("MF", "", "EU GDPR (Saint Martin)"),
    ("AX", "", "EU GDPR (Åland)"),
    // France's data protection law in its other territories.
    ("BL", "", "French data protection law"), ("PM", "", "French data protection law"),
    ("NC", "", "French data protection law"), ("PF", "", "French data protection law"),
    ("WF", "", "French data protection law"), ("TF", "", "French data protection law"),
    // The EEA outside the EU, and Norway's territories.
    ("IS", "", "EEA GDPR"), ("LI", "", "EEA GDPR"), ("NO", "", "EEA GDPR"), ("SJ", "", "EEA GDPR"), ("BV", "", "EEA GDPR"),
    // The UK and the places with laws modelled on its GDPR.
    ("GB", "", "UK GDPR"), ("UK", "", "UK GDPR"), ("GG", "", "Guernsey data protection law"),
    ("JE", "", "Jersey data protection law"), ("IM", "", "Isle of Man data protection law"),
    ("GI", "", "Gibraltar GDPR"),
    // Switzerland, and GDPR-style laws in Europe's small states and the Danish territories.
    ("CH", "", "Swiss FADP"), ("MC", "", "Monaco data protection law (2024)"), ("AD", "", "Andorra data protection law"),
    ("SM", "", "San Marino data protection law"), ("VA", "", "Vatican City"), ("FO", "", "Faroe Islands data protection law"),
    ("GL", "", "Greenland (Danish data protection law)"),
    // Elsewhere: written consent, registration or a prior assessment that spoken consent can't meet.
    ("CN", "", "China PIPL: separate consent, impact assessment, local representative"),
    ("RU", "", "Russia 152-FZ: written consent for biometric data"),
    ("TR", "", "Turkey KVKK: explicit consent, VERBIS registration and a local representative"),
    ("IN", "", "India SPDI Rules: consent in writing for biometric data (until the DPDP Rules take full effect, about May 2027)"),
];

/// Where Projord's server saw this computer's last request from (Cloudflare's country and region),
/// kept on this computer only, to decide where the voice print is offered.
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
pub struct Place {
    pub country: String,
    #[serde(default)]
    pub region: String,
    #[serde(default)]
    pub seen_ms: u64,
}

/// Whether it's offered here.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Offer {
    Yes,
    /// A place in [`BLOCKED`].
    NotHere,
    /// The place can't be told well enough.
    Unknown,
}

fn place_path() -> PathBuf {
    app_dir().join("place.json")
}

/// The place Projord's server last saw, if any.
pub fn server_place() -> Option<Place> {
    let p: Place = serde_json::from_slice(&std::fs::read(place_path()).ok()?).ok()?;
    (!p.country.is_empty()).then_some(p)
}

/// Keeps the `place` a Projord response carries ({"country": "US", "region": "IL"}), when it has
/// one: the agreement service, the account's /api/me and /api/usage. Nothing is sent for it.
pub fn note_place(body: &serde_json::Value) {
    let Some(p) = body.get("place").filter(|p| p.is_object()) else { return };
    let field = |k: &str| p.get(k).and_then(|v| v.as_str()).unwrap_or("").trim().to_uppercase();
    let place = Place { country: field("country"), region: field("region"), seen_ms: now_ms() };
    if place.country.is_empty() {
        return;
    }
    if let Ok(bytes) = serde_json::to_vec(&place) {
        let _ = std::fs::create_dir_all(app_dir());
        let _ = std::fs::write(place_path(), bytes);
    }
}

/// Whether (country, region) is in [`BLOCKED`]. A region of "" matches only a whole-country entry.
pub fn blocked(country: &str, region: &str) -> bool {
    let (c, r) = (country.trim().to_uppercase(), region.trim().to_uppercase());
    BLOCKED.iter().any(|(bc, br, _)| *bc == c && (br.is_empty() || (!r.is_empty() && *br == r)))
}

/// Countries where only some regions are blocked, so the region has to be known.
fn needs_region(country: &str) -> bool {
    BLOCKED.iter().any(|(c, r, _)| *c == country && !r.is_empty())
}

/// The decision from the two sources: blocked if either says a blocked place, offered only when
/// both are known (and the server's region too, in a country with blocked regions).
pub fn decide(computer: Option<&str>, server: Option<&Place>) -> Offer {
    if computer.is_some_and(|c| blocked(c, "")) || server.is_some_and(|p| blocked(&p.country, &p.region)) {
        return Offer::NotHere;
    }
    let known_server = server.is_some_and(|p| {
        let c = p.country.as_str();
        // Cloudflare's "unknown" (XX) and Tor (T1).
        c.len() == 2 && c != "XX" && c != "T1" && (!needs_region(c) || !p.region.is_empty())
    });
    // The computer set to one country while Projord saw another with blocked regions (a US
    // computer seen from Canada): the server's region decides, which is required above.
    if computer.is_some() && known_server {
        Offer::Yes
    } else {
        Offer::Unknown
    }
}

pub fn offered() -> Offer {
    decide(computer_country().as_deref(), server_place().as_ref())
}

/// The country this computer's region is set to, as a two-letter code, if it can be told.
pub fn computer_country() -> Option<String> {
    #[cfg(windows)]
    {
        crate::training_voice::region()
    }
    #[cfg(target_os = "macos")]
    {
        // System Settings > General > Language & Region > Region: "en_US", or "en_GB@rg=dezzzz"
        // when the region differs from the language's.
        let out = std::process::Command::new("defaults").args(["read", "-g", "AppleLocale"]).output().ok()?;
        country_from_locale(String::from_utf8_lossy(&out.stdout).trim())
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        ["LC_ALL", "LC_MEASUREMENT", "LC_MONETARY", "LANG"]
            .iter()
            .filter_map(|v| std::env::var(v).ok())
            .find_map(|l| country_from_locale(&l))
    }
}

/// "en_US.UTF-8" → US; "en_GB@rg=dezzzz" → DE; "C" or "POSIX" → None.
#[allow(dead_code)]
pub fn country_from_locale(locale: &str) -> Option<String> {
    if let Some(rg) = locale.split("rg=").nth(1) {
        let code: String = rg.chars().take(2).collect::<String>().to_uppercase();
        if code.len() == 2 && code.chars().all(|c| c.is_ascii_alphabetic()) {
            return Some(code);
        }
    }
    let base = locale.split(['.', '@']).next()?;
    let code = base.split(['_', '-']).nth(1)?.to_uppercase();
    (code.len() == 2 && code.chars().all(|c| c.is_ascii_alphabetic())).then_some(code)
}

// ---------------------------------------------------------------------------------------------
// The stored print

/// The consent and the print.
pub struct Stored {
    /// The notice agreed to, by [`NOTICE_VERSION`].
    pub notice_version: u32,
    /// When "I agree" was said, and what was heard.
    pub agreed_at_ms: u64,
    pub agreed_words: String,
    /// The model the print was made with: a new model needs a new print.
    pub model: String,
    pub print: Vec<f32>,
}

/// voiceprint.json: the consent in the open, the print locked (AES-256-GCM, lock.rs) with a key
/// kept in the system's credential store (vault.rs), so a copy of the file alone, or a backup of
/// it, can't be read.
#[derive(Serialize, Deserialize)]
struct OnDisk {
    notice_version: u32,
    agreed_at_ms: u64,
    agreed_words: String,
    model: String,
    /// The print, locked, base64.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    locked: String,
    /// Files from before locking had the print in the open; moved to `locked` when read.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    print: Vec<f32>,
}

/// The credential store entry for the print's key. A new one is made with each new print, and
/// deleted with it.
const KEY_ENTRY: &str = "voiceprint-key";

pub fn path() -> PathBuf {
    app_dir().join("voiceprint.json")
}

static ON: OnceLock<AtomicBool> = OnceLock::new();

fn on_flag() -> &'static AtomicBool {
    ON.get_or_init(|| {
        let ok = match read(&path()) {
            Found::Print(_) => true,
            // A print made with another model, agreed to under an older notice, or whose key is
            // gone, isn't used: it's deleted, and the person can ask for a new one.
            Found::Useless => {
                lock::shred(&path());
                false
            }
            // Kept for when the credential store is back; no voice print until then.
            Found::None | Found::StoreAway => false,
        };
        AtomicBool::new(ok)
    })
}

/// Whether Pano only answers the person's voice.
pub fn on() -> bool {
    on_flag().load(Ordering::Relaxed)
}

enum Found {
    None,
    Print(Stored),
    /// Can't ever be used: wrong model or notice, key gone, or changed.
    Useless,
    /// The credential store can't be reached: the print can't be read for now.
    StoreAway,
}

fn b64() -> base64::engine::GeneralPurpose {
    base64::engine::general_purpose::STANDARD
}

fn aad(d: &OnDisk) -> Vec<u8> {
    format!("panoram-voiceprint-v1|{}|{}|{}|{}", d.model, d.notice_version, d.agreed_at_ms, d.agreed_words).into_bytes()
}

fn key_from(text: &str) -> Option<[u8; 32]> {
    b64().decode(text.trim()).ok()?.try_into().ok()
}

fn read(at: &Path) -> Found {
    let Ok(bytes) = std::fs::read(at) else { return Found::None };
    let Ok(d) = serde_json::from_slice::<OnDisk>(&bytes) else { return Found::Useless };
    if d.model != MODEL || d.notice_version != NOTICE_VERSION {
        return Found::Useless;
    }
    if !d.print.is_empty() {
        // From before locking: locked now, and the open copy overwritten.
        if d.print.len() != DIM {
            return Found::Useless;
        }
        let s = Stored { notice_version: d.notice_version, agreed_at_ms: d.agreed_at_ms, agreed_words: d.agreed_words, model: d.model, print: d.print };
        return match write(at, &s) {
            Ok(()) => Found::Print(s),
            Err(_) if !crate::vault::available() => Found::StoreAway,
            Err(_) => Found::Useless,
        };
    }
    let key = match crate::vault::get(KEY_ENTRY) {
        Ok(Some(k)) => key_from(&k),
        Ok(None) => None,
        Err(_) => return Found::StoreAway,
    };
    let Some(key) = key else { return Found::Useless };
    match unlock(&d, &key) {
        Some(print) => Found::Print(Stored { notice_version: d.notice_version, agreed_at_ms: d.agreed_at_ms, agreed_words: d.agreed_words, model: d.model, print }),
        None => Found::Useless,
    }
}

/// The print from the file's locked field, if `key` opens it and nothing was changed.
fn unlock(d: &OnDisk, key: &[u8; 32]) -> Option<Vec<f32>> {
    let locked = b64().decode(&d.locked).ok()?;
    let plain = lock::unlock_bytes(key, &locked).ok()?;
    let (tag, nums) = plain.split_at_checked(aad(d).len())?;
    if tag != aad(d) || nums.len() != DIM * 4 {
        return None;
    }
    Some(nums.chunks_exact(4).map(|b| f32::from_le_bytes([b[0], b[1], b[2], b[3]])).collect())
}

/// Writes the print locked, with the key in the credential store (made if there's none). Fails,
/// keeping nothing, if the store can't be reached: the print is never kept in the open.
fn write(at: &Path, s: &Stored) -> Result<()> {
    let key = match crate::vault::get(KEY_ENTRY)?.as_deref().and_then(key_from) {
        Some(k) => k,
        None => {
            let k = lock::new_key()?;
            crate::vault::set(KEY_ENTRY, &b64().encode(k))?;
            k
        }
    };
    let mut d = OnDisk { notice_version: s.notice_version, agreed_at_ms: s.agreed_at_ms, agreed_words: s.agreed_words.clone(), model: s.model.clone(), locked: String::new(), print: vec![] };
    // The consent fields are bound into what's locked, so they can't be swapped onto another print.
    let mut plain = aad(&d);
    plain.extend(s.print.iter().flat_map(|f| f.to_le_bytes()));
    d.locked = b64().encode(lock::lock_bytes(&key, &plain)?);
    if let Some(dir) = at.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let tmp = at.with_extension("part");
    std::fs::write(&tmp, serde_json::to_vec(&d)?)?;
    // What was there before (an open print from an older version) is overwritten before it goes.
    if at.exists() {
        if let Ok(len) = std::fs::metadata(at).map(|m| m.len()) {
            let _ = std::fs::write(at, vec![0u8; len as usize]);
        }
    }
    std::fs::rename(&tmp, at)?;
    Ok(())
}

fn load() -> Option<Stored> {
    match read(&path()) {
        Found::Print(s) => Some(s),
        _ => None,
    }
}

fn save(s: &Stored) -> Result<()> {
    write(&path(), s)?;
    if let Ok(mut p) = PRINT.lock() {
        *p = Some(s.print.clone());
    }
    on_flag().store(true, Ordering::Relaxed);
    Ok(())
}

/// Deletes the print and the consent with it, at once, and its key. True if there was one.
pub fn forget() -> bool {
    let had = path().exists();
    remove(&path());
    if let Ok(mut p) = PRINT.lock() {
        *p = None;
    }
    on_flag().store(false, Ordering::Relaxed);
    had
}

/// Overwrites the file before deleting it, so the numbers don't linger on the disk where it was,
/// and deletes the key, so any copy left (a backup) can't be opened.
fn remove(at: &Path) {
    lock::shred(at);
    lock::shred(&at.with_extension("part"));
    let _ = crate::vault::delete(KEY_ENTRY);
}

static PRINT: Mutex<Option<Vec<f32>>> = Mutex::new(None);

fn print() -> Option<Vec<f32>> {
    let mut p = PRINT.lock().ok()?;
    if p.is_none() {
        *p = load().map(|s| s.print);
    }
    p.clone()
}

// ---------------------------------------------------------------------------------------------
// The model

/// The engine's window: one second (100 frames of 10 ms). gate.py measured it as good as two
/// seconds on spoken commands, at half the work.
pub const FRAMES: usize = 100;
pub(crate) const MELS: usize = 80;
const DIM: usize = 256;
/// Each of the model's last 2,560 rows (256 channels × 10 frequency bands) over 13 steps.
const ROWS: usize = 2560;
const STEPS: usize = 13;
/// Cosine similarity at or above which a voice is the person's. From the gate (docs in
/// projord-ai/training/voiceprint/README.md): see the numbers there before changing it.
pub const THRESHOLD: f32 = 0.42;
/// At most this many one-second windows per thing said (evenly spread), so the check stays
/// quick and leaves the graphics card to the transcription. Measured in the gate.
pub const CHECK_WINDOWS: usize = 2;
/// For the readings that make the print: all of each, up to this.
const READ_WINDOWS: usize = 12;

pub const MODEL: &str = "wespeaker-resnet34-lm-100";
pub const REPO: &str = "https://builds.projord.com/models/voiceprint-resnet34";
pub const BACKUP: &str = "https://huggingface.co/projord/voiceprint-resnet34/resolve/main";
pub const FILE: &str = "voiceprint.onnx";
pub const SHA256: &str = "bf1f14816c3e7b9bb07b71d5e40661bb9d29bda7b86101598a31e48e09d1129c";

pub fn dir() -> PathBuf {
    crate::config::models_dir().join("voiceprint")
}

/// Downloads the model if it's missing: from Projord, else Hugging Face, checked against its
/// SHA-256 either way.
pub fn ensure(dir: &Path, say: &dyn Fn(String)) -> Result<()> {
    std::fs::create_dir_all(dir)?;
    let to = dir.join(FILE);
    if to.exists() {
        return Ok(());
    }
    if let Err(e) = download(&format!("{REPO}/{FILE}"), &to, say) { // gate: download checks
        crate::logs::append("note", &format!("Voice print model from Projord failed ({e:#}); trying Hugging Face."));
        download(&format!("{BACKUP}/{FILE}"), &to, say)?;
    }
    Ok(())
}

fn download(url: &str, to: &Path, say: &dyn Fn(String)) -> Result<()> {
    crate::gate::check(url)?;
    use sha2::{Digest, Sha256};
    use std::io::{Read, Write};
    // The orb shows a download under way (orb.rs).
    let _transfer = crate::orb::transfer();
    let resp = ureq::get(url).call().map_err(|e| anyhow!("download {url}: {e}"))?;
    let total: u64 = resp.headers().get("content-length").and_then(|v| v.to_str().ok()).and_then(|v| v.parse().ok()).unwrap_or(0);
    let tmp = to.with_extension("part");
    let mut out = std::fs::File::create(&tmp)?;
    let mut reader = resp.into_body().into_with_config().limit(u64::MAX).reader();
    let mut buf = vec![0u8; 1 << 16];
    let mut hash = Sha256::new();
    let (mut done, mut next) = (0u64, 10u64);
    loop {
        let n = reader.read(&mut buf)?;
        if n == 0 {
            break;
        }
        out.write_all(&buf[..n])?;
        hash.update(&buf[..n]);
        done += n as u64;
        if total > 0 && done * 100 / total >= next {
            say(format!("Getting ready to learn your voice… {}%", done * 100 / total));
            next += 10;
        }
    }
    out.flush()?;
    drop(out);
    let got: String = hash.finalize().iter().map(|b| format!("{b:02x}")).collect();
    if got != SHA256 {
        let _ = std::fs::remove_file(&tmp);
        bail!("{url} isn't the expected file (SHA-256 {got})");
    }
    std::fs::rename(&tmp, to)?;
    Ok(())
}

/// The speaker model on Panoram's engine, and its last layer.
pub struct Model {
    engine: crate::neural::Engine,
    weight: Vec<f32>,
    bias: Vec<f32>,
    mean: Vec<f32>,
    banks: Vec<f32>,
    fft: Fft,
}

impl Model {
    pub fn load(dir: &Path, cpu_only: bool) -> Result<Model> {
        let bytes = std::fs::read(dir.join(FILE)).with_context(|| format!("reading {FILE}"))?;
        let (engine, mut head) = crate::neural::Engine::load_taking(&bytes, &["head.weight", "head.bias", "head.mean"], cpu_only)?;
        let mut take = |n: &str, len: usize| -> Result<Vec<f32>> {
            let v = head.remove(n).ok_or_else(|| anyhow!("{FILE} has no {n}"))?;
            if v.len() != len {
                bail!("{n} has {} numbers, not {len}", v.len());
            }
            Ok(v)
        };
        let (weight, bias, mean) = (take("head.weight", DIM * 2 * ROWS)?, take("head.bias", DIM)?, take("head.mean", DIM)?);
        Ok(Model { engine, weight, bias, mean, banks: mel_banks(), fft: Fft::new(FFT) })
    }

    pub fn describe(&self) -> String {
        self.engine.describe()
    }

    /// The voice in 16 kHz mono sound as 256 numbers of length one, or None if it's too short.
    pub fn embed(&mut self, pcm16: &[f32], max_windows: usize) -> Result<Option<Vec<f32>>> {
        let feats = fbank(pcm16, &self.banks, &self.fft);
        let n = feats.len() / MELS;
        // Under a third of a second of sound: too little to tell.
        if n < 30 {
            return Ok(None);
        }
        let mut sum = vec![0f32; DIM];
        let mut x = vec![0f32; MELS * FRAMES];
        for start in windows(n, max_windows) {
            // (1, 1, 80, 100): each mel band's 100 frames in turn; a short clip repeated.
            for t in 0..FRAMES {
                let src = (start + t) % n;
                for m in 0..MELS {
                    x[m * FRAMES + t] = feats[src * MELS + m];
                }
            }
            let out = self.engine.run_once(&[("x", &x)])?;
            let y = out.into_values().next().ok_or_else(|| anyhow!("no output"))?;
            let e = self.head(&y)?;
            for (s, v) in sum.iter_mut().zip(&e) {
                *s += v;
            }
        }
        Ok(Some(unit(sum)))
    }

    /// Each row's mean and standard deviation over time, the fully connected layer, the mean voice
    /// taken off, and length one.
    fn head(&self, y: &[f32]) -> Result<Vec<f32>> {
        if y.len() != ROWS * STEPS {
            bail!("the model gave {} numbers, not {}", y.len(), ROWS * STEPS);
        }
        let mut pooled = vec![0f32; 2 * ROWS];
        for r in 0..ROWS {
            let row = &y[r * STEPS..(r + 1) * STEPS];
            let mean = row.iter().sum::<f32>() / STEPS as f32;
            let var = row.iter().map(|v| (v - mean) * (v - mean)).sum::<f32>() / (STEPS - 1) as f32 + 1e-8;
            pooled[r] = mean;
            pooled[ROWS + r] = var.sqrt();
        }
        let mut e = vec![0f32; DIM];
        for (o, out) in e.iter_mut().enumerate() {
            let w = &self.weight[o * 2 * ROWS..(o + 1) * 2 * ROWS];
            *out = w.iter().zip(&pooled).map(|(a, b)| a * b).sum::<f32>() + self.bias[o] - self.mean[o];
        }
        Ok(unit(e))
    }
}

/// Where the one-second windows start in `n` frames: one window for a clip up to a second (it's
/// repeated to fill it), else windows half overlapping with the last ending at the end, at most
/// `max` spread evenly.
fn windows(n: usize, max: usize) -> Vec<usize> {
    if n <= FRAMES {
        return vec![0];
    }
    let mut starts: Vec<usize> = (0..=n - FRAMES).step_by(FRAMES / 2).collect();
    if *starts.last().unwrap() != n - FRAMES {
        starts.push(n - FRAMES);
    }
    if starts.len() > max {
        let k = starts.len();
        starts = if max <= 1 { vec![(n - FRAMES) / 2] } else { (0..max).map(|i| starts[i * (k - 1) / (max - 1)]).collect() };
    }
    starts
}

fn unit(mut v: Vec<f32>) -> Vec<f32> {
    let n = v.iter().map(|x| x * x).sum::<f32>().sqrt().max(1e-12);
    v.iter_mut().for_each(|x| *x /= n);
    v
}

pub fn similarity(a: &[f32], b: &[f32]) -> f32 {
    a.iter().zip(b).map(|(x, y)| x * y).sum()
}

// ---------------------------------------------------------------------------------------------
// Kaldi filterbank features, as WeSpeaker computes them (projord-ai/training/voiceprint/fbank.py)

pub(crate) const FRAME: usize = 400;
pub(crate) const HOP: usize = 160;
pub(crate) const FFT: usize = 512;

fn mel(f: f64) -> f64 {
    1127.0 * (1.0 + f / 700.0).ln()
}

/// (80, 257) triangular filters on Kaldi's mel scale, 20 Hz to 8 kHz.
pub(crate) fn mel_banks() -> Vec<f32> {
    let (lo, hi) = (mel(20.0), mel(8000.0));
    let delta = (hi - lo) / (MELS + 1) as f64;
    let bins = FFT / 2 + 1;
    let mut b = vec![0f32; MELS * bins];
    for m in 0..MELS {
        let (left, center, right) = (lo + m as f64 * delta, lo + (m + 1) as f64 * delta, lo + (m + 2) as f64 * delta);
        for i in 0..FFT / 2 {
            let f = mel(i as f64 * 16000.0 / FFT as f64);
            let up = (f - left) / (center - left);
            let down = (right - f) / (right - center);
            b[m * bins + i] = up.min(down).max(0.0) as f32;
        }
    }
    b
}

/// 80 log mel energies per 10 ms (frames × 80), each band's mean over the clip taken off.
pub(crate) fn fbank(pcm16: &[f32], banks: &[f32], fft: &Fft) -> Vec<f32> {
    if pcm16.len() < FRAME {
        return vec![];
    }
    let n = 1 + (pcm16.len() - FRAME) / HOP;
    let window: Vec<f64> = (0..FRAME).map(|i| 0.54 - 0.46 * (2.0 * std::f64::consts::PI * i as f64 / (FRAME - 1) as f64).cos()).collect();
    let bins = FFT / 2 + 1;
    let mut out = vec![0f32; n * MELS];
    let mut frame = vec![0f64; FRAME];
    let (mut re, mut im) = (vec![0f64; FFT], vec![0f64; FFT]);
    let mut power = vec![0f64; bins];
    for t in 0..n {
        let s = &pcm16[t * HOP..t * HOP + FRAME];
        let dc = s.iter().map(|&v| v as f64 * 32768.0).sum::<f64>() / FRAME as f64;
        for (i, f) in frame.iter_mut().enumerate() {
            *f = s[i] as f64 * 32768.0 - dc;
        }
        for i in 0..FFT {
            im[i] = 0.0;
            re[i] = if i < FRAME {
                let prev = if i == 0 { frame[0] } else { frame[i - 1] };
                (frame[i] - 0.97 * prev) * window[i]
            } else {
                0.0
            };
        }
        fft.run(&mut re, &mut im);
        for k in 0..bins {
            power[k] = re[k] * re[k] + im[k] * im[k];
        }
        for m in 0..MELS {
            let e: f64 = banks[m * bins..(m + 1) * bins].iter().zip(&power).map(|(w, p)| *w as f64 * p).sum();
            out[t * MELS + m] = e.max(f32::EPSILON as f64).ln() as f32;
        }
    }
    for m in 0..MELS {
        let mean = (0..n).map(|t| out[t * MELS + m]).sum::<f32>() / n as f32;
        for t in 0..n {
            out[t * MELS + m] -= mean;
        }
    }
    out
}

/// A radix-2 complex FFT of one size.
pub(crate) struct Fft {
    n: usize,
    cos: Vec<f64>,
    sin: Vec<f64>,
}

impl Fft {
    pub(crate) fn new(n: usize) -> Fft {
        let (cos, sin) = (0..n / 2).map(|k| {
            let a = -2.0 * std::f64::consts::PI * k as f64 / n as f64;
            (a.cos(), a.sin())
        }).unzip();
        Fft { n, cos, sin }
    }

    fn run(&self, re: &mut [f64], im: &mut [f64]) {
        let n = self.n;
        let mut j = 0;
        for i in 1..n {
            let mut bit = n >> 1;
            while j & bit != 0 {
                j ^= bit;
                bit >>= 1;
            }
            j |= bit;
            if i < j {
                re.swap(i, j);
                im.swap(i, j);
            }
        }
        let mut len = 2;
        while len <= n {
            let step = n / len;
            for start in (0..n).step_by(len) {
                for k in 0..len / 2 {
                    let (c, s) = (self.cos[k * step], self.sin[k * step]);
                    let (a, b) = (start + k, start + k + len / 2);
                    let (xr, xi) = (re[b] * c - im[b] * s, re[b] * s + im[b] * c);
                    re[b] = re[a] - xr;
                    im[b] = im[a] - xi;
                    re[a] += xr;
                    im[a] += xi;
                }
            }
            len <<= 1;
        }
    }
}

// ---------------------------------------------------------------------------------------------
// Checking each thing said, beside the transcription

enum Job {
    Check(Vec<f32>, Sender<Option<bool>>),
    Embed(Vec<f32>, Sender<Result<Option<Vec<f32>>>>),
}

static WORKER: OnceLock<Sender<Job>> = OnceLock::new();

/// The worker that owns the model, started on first use; the model loads on its first job.
fn worker() -> &'static Sender<Job> {
    WORKER.get_or_init(|| {
        let (tx, rx) = crossbeam_channel::unbounded::<Job>();
        let _ = std::thread::Builder::new().name("voiceprint".into()).spawn(move || work(rx));
        tx
    })
}

fn work(rx: Receiver<Job>) {
    let mut model: Option<Model> = None;
    let get = |model: &mut Option<Model>| -> Result<()> {
        if model.is_none() {
            let d = dir();
            ensure(&d, &|_| {})?;
            let m = Model::load(&d, false)?;
            crate::device::note("voiceprint", m.describe());
            *model = Some(m);
        }
        Ok(())
    };
    for job in rx {
        match job {
            Job::Check(pcm, reply) => {
                let verdict = (|| -> Result<Option<bool>> {
                    let Some(p) = print() else { return Ok(None) };
                    get(&mut model)?;
                    if pcm.is_empty() {
                        return Ok(None);
                    }
                    let e = model.as_mut().unwrap().embed(&pcm, CHECK_WINDOWS)?;
                    Ok(e.map(|e| similarity(&e, &p) >= THRESHOLD))
                })();
                let _ = reply.send(verdict.unwrap_or_else(|e| {
                    crate::logs::append("note", &format!("Voice print check failed: {e:#}"));
                    None
                }));
            }
            Job::Embed(pcm, reply) => {
                let r = get(&mut model).and_then(|_| model.as_mut().unwrap().embed(&pcm, READ_WINDOWS));
                let _ = reply.send(r);
            }
        }
    }
}

/// A check started on something said: its answer is waited for only once the words are known.
pub struct Pending(Option<(Receiver<Option<bool>>, Instant)>);

/// Starts checking whether this is the person's voice, beside the transcription. Nothing happens
/// when the voice print is off.
pub fn check(pcm16: &[f32]) -> Pending {
    if !on() {
        return Pending(None);
    }
    let (tx, rx) = crossbeam_channel::bounded(1);
    if worker().send(Job::Check(pcm16.to_vec(), tx)).is_err() {
        return Pending(None);
    }
    Pending(Some((rx, Instant::now())))
}

impl Pending {
    /// Some(true) for the person's voice, Some(false) for another, None when it's off or can't
    /// be told (then it's let through). Also how long the wait was, for the log.
    pub fn verdict(self) -> (Option<bool>, Duration) {
        let Some((rx, _)) = self.0 else { return (None, Duration::ZERO) };
        let waited = Instant::now();
        // Never holds up what was said for long: a check that takes over two seconds lets it through.
        let v = rx.recv_timeout(Duration::from_secs(2)).ok().flatten();
        (v, waited.elapsed())
    }
}

/// The 256 numbers for one reading (blocking; for making the print).
pub fn embed(pcm16: &[f32]) -> Result<Option<Vec<f32>>> {
    let (tx, rx) = crossbeam_channel::bounded(1);
    worker().send(Job::Embed(pcm16.to_vec(), tx)).map_err(|_| anyhow!("the voice print worker stopped"))?;
    rx.recv().map_err(|_| anyhow!("the voice print worker stopped"))?
}

/// Makes the print from the readings, keeping only those that agree with the rest (someone else
/// reading one, or a loud noise, is left out). Needs three that agree.
pub fn make(readings: &[Vec<f32>], agreed_words: &str) -> Result<bool> {
    let mut prints = vec![];
    for r in readings {
        if let Some(e) = embed(r)? {
            prints.push(e);
        }
    }
    let keep: Vec<&Vec<f32>> = prints
        .iter()
        .enumerate()
        .filter(|(i, p)| {
            let others: Vec<f32> = unit((0..DIM).map(|d| prints.iter().enumerate().filter(|(j, _)| j != i).map(|(_, q)| q[d]).sum()).collect());
            prints.len() < 2 || similarity(p, &others) >= THRESHOLD
        })
        .map(|(_, p)| p)
        .collect();
    if keep.len() < 3 {
        return Ok(false);
    }
    let print = unit((0..DIM).map(|d| keep.iter().map(|p| p[d]).sum()).collect());
    save(&Stored { notice_version: NOTICE_VERSION, agreed_at_ms: now_ms(), agreed_words: agreed_words.trim().to_string(), model: MODEL.into(), print })?;
    Ok(true)
}

fn now_ms() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis() as u64).unwrap_or(0)
}

// ---------------------------------------------------------------------------------------------
// By voice

fn words(text: &str) -> Vec<String> {
    text.to_lowercase()
        .replace('\u{2019}', "'")
        .split(|c: char| !(c.is_alphanumeric() || c == '\''))
        .filter(|w| !w.is_empty())
        .map(str::to_string)
        .collect()
}

/// Whether Pano's name was said: another voice is still answered then.
pub fn says_name(text: &str) -> bool {
    words(text).iter().any(|w| matches!(w.as_str(), "pano" | "panno" | "panoram" | "panorama" | "piano" | "pando"))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Ask {
    On,
    Off,
    Status,
}

/// Asking for the voice print, in any wording: about one's voice (a voice print, "my voice",
/// "only me") and what to do with it.
pub fn ask(text: &str) -> Option<Ask> {
    let w = words(text);
    let joined = format!(" {} ", w.join(" "));
    let has = |s: &str| joined.contains(&format!(" {s} "));
    let print = has("voice print") || has("voiceprint") || has("voice prints") || has("voice id") || has("voice recognition");
    let my_voice = has("my voice") || has("my voice's");
    let only_me = (has("only") || has("just")) && (has("me") || my_voice || has("mine"))
        && (has("answer") || has("listen") || has("respond") || has("reply") || has("hear") || has("talk") || has("react"));
    let ignore_others = has("ignore") && (has("other people") || has("other voices") || has("everyone else") || has("anyone else") || has("other people's"));
    if !(print || my_voice || only_me || ignore_others) {
        return None;
    }
    let off = (print || my_voice || only_me)
        && !ignore_others
        && (has("forget") || has("delete") || has("remove") || has("erase") || has("turn off") || has("switch off")
            || has("disable") || has("stop") || has("don't") || has("do not") || joined.trim_end().ends_with(" off"));
    if off {
        // "Forget my voice", "turn off voice print", "don't only listen to me".
        return Some(Ask::Off);
    }
    if w.first().is_some_and(|f| matches!(f.as_str(), "is" | "are" | "do" | "does" | "what's" | "what" | "have" | "did")) {
        return Some(Ask::Status);
    }
    // "Only answer my voice", "ignore other people", "set up a voice print", "learn my voice".
    let learn = has("learn") || has("recognize") || has("recognise") || has("know") || has("remember");
    let on = only_me
        || ignore_others
        || (print
            && (learn || has("set up") || has("make") || has("create") || has("turn on") || has("switch on") || has("enable")
                || has("start") || has("use") || has("record") || joined.trim_end().ends_with(" on")))
        || (my_voice && learn);
    on.then_some(Ask::On)
}

/// The agreement: the exact words, as for the terms.
pub fn is_agreement(text: &str) -> bool {
    let w: Vec<String> = words(text).into_iter().filter(|w| !matches!(w.as_str(), "pano" | "panno" | "okay" | "ok" | "yes" | "yeah")).collect();
    w == ["i", "agree"]
}

/// A no, or "never mind".
pub fn is_no(text: &str) -> bool {
    let w = words(text);
    let j = w.join(" ");
    matches!(w.first().map(String::as_str), Some("no" | "nope" | "nah" | "cancel" | "stop"))
        || j.contains("never mind")
        || j.contains("don't agree")
        || j.contains("do not agree")
        || j.contains("disagree")
        || j.contains("not now")
        || j.contains("forget it")
        || j.contains("rather not")
}

/// Whether a reading was read: at least half the sentence's words were heard.
pub fn read_well(sentence: &str, heard: &str) -> bool {
    let want = words(sentence);
    let got = words(heard);
    let hits = want.iter().filter(|w| got.contains(w)).count();
    hits * 2 >= want.len()
}

/// The page the notice links to.
pub const LINKS: crate::ui_state::Links = &[("Privacy Policy", crate::config::PRIVACY_URL)];

/// Loads the model ahead of the first check, when the voice print is on.
pub fn warm() {
    if on() {
        let _ = worker().send(Job::Check(vec![], crossbeam_channel::bounded(1).0));
    }
}

/// Raised when the notice changes in a way that needs agreeing again.
pub const NOTICE_VERSION: u32 = 1;

// Lines Pano says (drafts for the owner, Dec 2026).

pub const NOT_HERE: &str = "I'm sorry, I can't learn your voice where you are. The privacy laws there make it risky, so it's turned off in your area.";
pub const UNKNOWN: &str = "I'm sorry, I can't learn your voice yet. I only do that where the law allows it, and right now I can't tell where this computer is.";
pub const NOTICE: &str = "Sure. To know your voice, I'd make a voice print: a short summary of how you sound, worked out from a few sentences you read to me. It's biometric data, so here's how I'd handle it. It stays on this computer, and it's never sent or sold to anyone, Projord included. I keep it until you ask me to forget your voice, which deletes it straight away, and deleting Panoram's data folder deletes it too. While it's on, I'll ignore other voices unless they say my name. If that's okay with you, say \u{201c}I agree\u{201d}.";
pub const NOTICE_AGAIN: &str = "To go ahead I need to hear you say \u{201c}I agree\u{201d}. Or we can leave it for now.";
pub const CANCELLED: &str = "Okay, I won't learn your voice. I'll keep answering anyone.";
pub const READ_INTRO: &str = "Thanks. Now read me the sentence on the screen, the way you'd normally talk.";
pub const READ_NEXT: &str = "And this one.";
pub const READ_AGAIN: &str = "I didn't quite catch that one. Could you read it again?";
pub const PREPARING: &str = "One moment while I get ready to learn your voice.";
pub const DONE: &str = "Got it. From now on I'll only answer your voice. Anyone else needs to say my name first.";
pub const FAILED: &str = "I couldn't hear you clearly enough to learn your voice, so I didn't keep anything. We can try again whenever you like, somewhere a little quieter.";
pub const BROKEN: &str = "Something went wrong getting ready to learn your voice, so I didn't keep anything. We can try again in a little while.";
pub const OFF: &str = "Done. I've deleted your voice print, and I'll answer anyone again.";
pub const OFF_NONE: &str = "I don't have a voice print for you, so there's nothing to delete. I answer anyone who talks to me.";
pub const STATUS_ON: &str = "Yes. I only answer your voice, and anyone else needs to say my name first.";
pub const STATUS_OFF: &str = "No, I answer anyone who talks to me right now.";
pub const ALREADY: &str = "I already know your voice. I only answer you, unless someone else says my name.";

/// What's read to make the print: varied sounds, each about four seconds aloud.
pub const READINGS: &[&str] = &[
    "The quick brown fox jumps over the lazy dog by the river.",
    "Please open my email and read me the newest message from work.",
    "On sunny afternoons we walked to the market for fresh bread and plums.",
    "Turn the music down a little, then remind me to call home at six.",
];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn places() {
        assert!(blocked("us", "il"));
        assert!(blocked("DE", ""));
        assert!(blocked("CA", "QC"));
        assert!(!blocked("US", "CA"));
        assert!(!blocked("US", ""));
        assert!(!blocked("CA", "ON"));
        let p = |c: &str, r: &str| Place { country: c.into(), region: r.into(), seen_ms: 0 };
        // Both known and allowed.
        assert_eq!(decide(Some("US"), Some(&p("US", "CA"))), Offer::Yes);
        assert_eq!(decide(Some("JP"), Some(&p("JP", ""))), Offer::Yes);
        // Either one says a blocked place.
        assert_eq!(decide(Some("US"), Some(&p("US", "IL"))), Offer::NotHere);
        assert_eq!(decide(Some("FR"), Some(&p("US", "CA"))), Offer::NotHere);
        assert_eq!(decide(None, Some(&p("GB", ""))), Offer::NotHere);
        assert_eq!(decide(Some("CH"), None), Offer::NotHere);
        // Can't be known.
        assert_eq!(decide(Some("US"), None), Offer::Unknown);
        assert_eq!(decide(None, Some(&p("US", "CA"))), Offer::Unknown);
        assert_eq!(decide(Some("US"), Some(&p("US", ""))), Offer::Unknown);
        assert_eq!(decide(Some("CA"), Some(&p("CA", ""))), Offer::Unknown);
        assert_eq!(decide(Some("US"), Some(&p("XX", ""))), Offer::Unknown);
        assert_eq!(decide(Some("US"), Some(&p("T1", ""))), Offer::Unknown);
        // Every entry is a two-letter code.
        for (c, r, _) in BLOCKED {
            assert!(c.len() == 2 && c.chars().all(|c| c.is_ascii_uppercase()), "{c}");
            assert!(r.is_empty() || r.chars().all(|c| c.is_ascii_uppercase()), "{r}");
        }
    }

    #[test]
    fn locales() {
        assert_eq!(country_from_locale("en_US.UTF-8").as_deref(), Some("US"));
        assert_eq!(country_from_locale("en_GB@rg=dezzzz").as_deref(), Some("DE"));
        assert_eq!(country_from_locale("de_AT").as_deref(), Some("AT"));
        assert_eq!(country_from_locale("C.UTF-8"), None);
        assert_eq!(country_from_locale("POSIX"), None);
    }

    #[test]
    fn hears_the_asks() {
        for on in [
            "only answer my voice",
            "Pano, only listen to me",
            "can you just respond to me from now on",
            "learn my voice",
            "set up a voice print",
            "turn on voice print",
            "ignore other people",
            "I want you to recognize my voice",
        ] {
            assert_eq!(ask(on), Some(Ask::On), "{on}");
        }
        for off in [
            "turn off voice print",
            "forget my voice",
            "delete my voice print",
            "stop only answering my voice",
            "don't only listen to me",
            "voice print off",
            "you can answer anyone again, forget my voice",
        ] {
            assert_eq!(ask(off), Some(Ask::Off), "{off}");
        }
        for status in ["is voice print on", "do you have my voice print", "are you only listening to my voice?"] {
            assert_eq!(ask(status), Some(Ask::Status), "{status}");
        }
        for other in ["open Spotify", "turn up the volume", "what voices are there", "use Fenrir", "stop talking", "talk to me", "read me my email", "let me hear Fenrir"] {
            assert_eq!(ask(other), None, "{other}");
        }
    }

    #[test]
    fn agreement_is_the_exact_words() {
        assert!(is_agreement("I agree."));
        assert!(is_agreement("Yes, I agree"));
        assert!(!is_agreement("I guess I agree"));
        assert!(!is_agreement("I don't agree"));
        assert!(!is_agreement("sure"));
        assert!(is_no("no thanks"));
        assert!(is_no("never mind"));
        assert!(!is_no("I agree"));
    }

    #[test]
    fn readings() {
        assert!(read_well(READINGS[0], "the quick brown fox jumped over the lazy dog"));
        assert!(!read_well(READINGS[0], "open Spotify"));
    }

    #[test]
    fn names() {
        assert!(says_name("Pano, open Spotify"));
        assert!(!says_name("open Spotify"));
    }

    #[test]
    fn fft_matches_a_plain_transform() {
        let n = 16;
        let f = Fft::new(n);
        let x: Vec<f64> = (0..n).map(|i| ((i * 7 + 3) % 11) as f64 - 5.0).collect();
        let (mut re, mut im) = (x.clone(), vec![0.0; n]);
        f.run(&mut re, &mut im);
        for k in 0..n {
            let (mut r, mut i) = (0.0, 0.0);
            for (t, v) in x.iter().enumerate() {
                let a = -2.0 * std::f64::consts::PI * (k * t) as f64 / n as f64;
                r += v * a.cos();
                i += v * a.sin();
            }
            assert!((r - re[k]).abs() < 1e-9 && (i - im[k]).abs() < 1e-9);
        }
    }

    /// The gate (projord-ai/training/voiceprint/README.md): false accepts and false rejects at [`THRESHOLD`],
    /// and how long the check holds up the words, on this computer's model files.
    ///   PANORAM_VOICEPRINT_YOU=<folder of the user's 16 kHz clips, never in the repo>
    ///   PANORAM_VOICEPRINT_OTHERS=<folder of other voices' 16 kHz clips>
    ///   cargo test --profile quick voiceprint::tests::gate -- --ignored --nocapture
    #[test]
    #[ignore]
    fn gate() {
        let list = |var: &str| -> Vec<PathBuf> {
            let d = std::env::var(var).unwrap_or_else(|_| panic!("set {var}"));
            let mut v: Vec<PathBuf> = std::fs::read_dir(d).unwrap().flatten().map(|e| e.path()).filter(|p| p.extension().is_some_and(|x| x == "wav")).collect();
            v.sort();
            v
        };
        let (mine, others) = (list("PANORAM_VOICEPRINT_YOU"), list("PANORAM_VOICEPRINT_OTHERS"));
        let read = |p: &Path| crate::whisper::read_wav(p).unwrap();
        let d = dir();
        ensure(&d, &|_| {}).unwrap();
        let windows_each: usize = std::env::var("PANORAM_VOICEPRINT_WINDOWS").ok().and_then(|v| v.parse().ok()).unwrap_or(CHECK_WINDOWS);
        println!("windows per clip: {windows_each}");
        for cpu_only in [false, true] {
            let mut m = Model::load(&d, cpu_only).unwrap();
            println!("\n== {}", m.describe());
            // The print from eight of the user's clips spread through the list; the rest tested.
            let step = (mine.len() / 8).max(1);
            let enrol: Vec<&PathBuf> = mine.iter().step_by(step).take(8).collect();
            let sum: Vec<f32> = enrol.iter().map(|p| m.embed(&read(p), READ_WINDOWS).unwrap().unwrap()).fold(vec![0f32; DIM], |a, e| a.iter().zip(&e).map(|(x, y)| x + y).collect());
            let print = unit(sum);
            let mut times = vec![];
            let mut score = |p: &Path| {
                let pcm = read(p);
                let t = Instant::now();
                let e = m.embed(&pcm, windows_each).unwrap();
                times.push((t.elapsed().as_secs_f64() * 1000.0, pcm.len() as f64 / 16000.0));
                e.map(|e| similarity(&e, &print))
            };
            let you: Vec<f32> = mine.iter().filter(|p| !enrol.contains(p)).filter_map(|p| score(p)).collect();
            let them: Vec<(String, f32)> = others.iter().filter_map(|p| score(p).map(|s| (p.file_name().unwrap().to_string_lossy().to_string(), s))).collect();
            let fr = you.iter().filter(|s| **s < THRESHOLD).count();
            let fa = them.iter().filter(|(_, s)| *s >= THRESHOLD).count();
            let fa_tts = them.iter().filter(|(n, s)| n.starts_with("synthetic") && *s >= THRESHOLD).count();
            let tts = them.iter().filter(|(n, _)| n.starts_with("synthetic")).count();
            println!("threshold {THRESHOLD}: false rejects {fr} of {} ({:.2}%), false accepts {fa} of {} ({:.2}%; computer voices {fa_tts} of {tts})", you.len(), 100.0 * fr as f64 / you.len() as f64, them.len(), 100.0 * fa as f64 / them.len() as f64);
            for (n, sc) in them.iter().filter(|(_, sc)| *sc >= THRESHOLD - 0.05) {
                println!("  near or over: {n} {sc:.3}");
            }
            for t in [0.30f32, 0.34, 0.36, 0.38, 0.40, 0.42, 0.45] {
                let fr = you.iter().filter(|s| **s < t).count();
                let fa = them.iter().filter(|(_, s)| *s >= t).count();
                println!("  at {t:.2}: false rejects {:.2}%, false accepts {:.2}%", 100.0 * fr as f64 / you.len() as f64, 100.0 * fa as f64 / them.len() as f64);
            }
            println!("your lowest {:.3}, others' highest {:.3}", you.iter().cloned().fold(1.0, f32::min), them.iter().map(|t| t.1).fold(-1.0, f32::max));
            times.sort_by(|a, b| a.0.total_cmp(&b.0));
            let mean = times.iter().map(|t| t.0).sum::<f64>() / times.len() as f64;
            println!("check: median {:.1} ms, mean {mean:.1} ms, slowest {:.1} ms ({:.1} s clip)", times[times.len() / 2].0, times.last().unwrap().0, times.last().unwrap().1);
        }
        // What the check adds after the words: it runs beside the transcription, so only the part
        // that outlasts it. Measured the way ears.rs does it.
        let wd = crate::whisper::hearing_dir();
        let Ok(mut stt) = crate::whisper::Stt::load(&wd) else { return println!("no speech model to compare with") };
        let _ = stt.set_language(crate::lang::default());
        // Only for the timing: a stand-in print in memory (the file isn't touched).
        on_flag().store(true, Ordering::Relaxed);
        *PRINT.lock().unwrap() = Some(unit(vec![1.0; DIM]));
        // Loads the model first, as starting Panoram does (engine.rs).
        let _ = check(&[0.0; 16000]).verdict();
        let long = mine.iter().filter(|p| read(p).len() >= 16 * 2300).count();
        println!("{long} of {} clips are long enough to be checked while still being said", mine.len());
        let (mut alone, mut with, mut waits) = (vec![], vec![], vec![]);
        // Each clip both ways, the order swapped every other clip, so the card's clock and the
        // clip affect both the same.
        for round in 0..2 {
            for (i, p) in mine.iter().enumerate() {
                let pcm = read(p);
                let checked_first = (i + round) % 2 == 0;
                for checked in [checked_first, !checked_first] {
                    // A longer stretch is checked while it's still being said (ears.rs), so the
                    // check is done before the words are transcribed.
                    let early = (checked && pcm.len() >= 16 * 2300).then(|| check(&pcm[..16 * 2300]).verdict());
                    let t = Instant::now();
                    if checked && early.is_some() {
                        let _ = stt.transcribe(&pcm);
                        with.push(t.elapsed().as_secs_f64() * 1000.0);
                        waits.push(0.0);
                    } else if checked {
                        let c = check(&pcm);
                        let _ = stt.transcribe(&pcm);
                        let (_, waited) = c.verdict();
                        with.push(t.elapsed().as_secs_f64() * 1000.0);
                        waits.push(waited.as_secs_f64() * 1000.0);
                    } else {
                        let _ = stt.transcribe(&pcm);
                        alone.push(t.elapsed().as_secs_f64() * 1000.0);
                    }
                }
            }
        }
        *PRINT.lock().unwrap() = None;
        on_flag().store(false, Ordering::Relaxed);
        let med = |v: &mut Vec<f64>| {
            v.sort_by(f64::total_cmp);
            v[v.len() / 2]
        };
        let mean = |v: &[f64]| v.iter().sum::<f64>() / v.len() as f64;
        println!(
            "\nspeech to router over {} clips: words alone median {:.1} ms (mean {:.1}), words with the check median {:.1} ms (mean {:.1}); waited for the check after the words: median {:.1} ms, most {:.1} ms",
            alone.len(),
            med(&mut alone.clone()),
            mean(&alone),
            med(&mut with.clone()),
            mean(&with),
            med(&mut waits.clone()),
            waits.iter().cloned().fold(0.0, f64::max)
        );
    }

    #[test]
    fn window_starts() {
        assert_eq!(windows(40, 6), vec![0]);
        assert_eq!(windows(100, 6), vec![0]);
        assert_eq!(windows(180, 6), vec![0, 50, 80]);
        let long = windows(2000, 6);
        assert_eq!(long.len(), 6);
        assert_eq!(*long.last().unwrap(), 1900);
        assert_eq!(windows(2000, 2), vec![0, 1900]);
        assert_eq!(windows(300, 1), vec![100]);
    }
}

#[cfg(test)]
mod locked_tests {
    use super::*;
    use crate::vault::store;

    fn temp(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("panoram-vp-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir.join("voiceprint.json")
    }

    fn sample() -> Stored {
        let print = unit((0..DIM).map(|i| ((i * 37 % 101) as f32 - 50.0) / 7.0).collect());
        Stored { notice_version: NOTICE_VERSION, agreed_at_ms: 1_766_000_000_000, agreed_words: "I agree.".into(), model: MODEL.into(), print }
    }

    fn print_bytes(s: &Stored) -> Vec<u8> {
        s.print.iter().flat_map(|f| f.to_le_bytes()).collect()
    }

    /// The print is locked on disk: no number of it in the file, and it reads back the same.
    #[test]
    fn locked_round_trip() {
        store::set_available(true);
        let at = temp("round");
        let s = sample();
        write(&at, &s).unwrap();
        let bytes = std::fs::read(&at).unwrap();
        let text = String::from_utf8_lossy(&bytes);
        assert!(!text.contains("\"print\""), "{text}");
        assert!(!bytes.windows(16).any(|w| w == &print_bytes(&s)[..16]));
        assert!(!text.contains(&format!("{}", s.print[0])), "a number of the print shows");
        assert!(!at.with_extension("part").exists(), "no plain or partial file left behind");
        crate::vault::reset_session();
        let Found::Print(back) = read(&at) else { panic!("didn't read back") };
        assert_eq!(back.print, s.print);
        assert_eq!(back.agreed_words, "I agree.");
        let _ = std::fs::remove_dir_all(at.parent().unwrap());
    }

    /// The wrong key, no key, a changed file or no credential store: no voice print, no crash.
    #[test]
    fn wrong_key_or_no_store() {
        store::set_available(true);
        let at = temp("wrong");
        write(&at, &sample()).unwrap();

        crate::vault::set(KEY_ENTRY, &b64().encode(lock::new_key().unwrap())).unwrap();
        assert!(matches!(read(&at), Found::Useless), "another key");

        crate::vault::delete(KEY_ENTRY).unwrap();
        assert!(matches!(read(&at), Found::Useless), "no key");

        write(&at, &sample()).unwrap();
        let mut d: OnDisk = serde_json::from_slice(&std::fs::read(&at).unwrap()).unwrap();
        d.agreed_words = "something else".into();
        std::fs::write(&at, serde_json::to_vec(&d).unwrap()).unwrap();
        assert!(matches!(read(&at), Found::Useless), "consent changed after locking");

        write(&at, &sample()).unwrap();
        store::set_available(false);
        assert!(matches!(read(&at), Found::StoreAway), "store away: not read, but kept");
        assert!(at.exists());
        let other = temp("nostore");
        assert!(write(&other, &sample()).is_err(), "never kept in the open");
        assert!(!other.exists() || !String::from_utf8_lossy(&std::fs::read(&other).unwrap()).contains("print"));
        store::set_available(true);
        let _ = std::fs::remove_dir_all(at.parent().unwrap());
        let _ = std::fs::remove_dir_all(other.parent().unwrap());
    }

    /// A file from before locking is locked when read, and its open copy is gone.
    #[test]
    fn migrates_an_open_print() {
        store::set_available(true);
        let at = temp("migrate");
        let s = sample();
        let old = serde_json::json!({
            "notice_version": s.notice_version, "agreed_at_ms": s.agreed_at_ms, "agreed_words": s.agreed_words,
            "model": s.model, "print": s.print,
        });
        std::fs::write(&at, old.to_string()).unwrap();
        let Found::Print(back) = read(&at) else { panic!("not migrated") };
        assert_eq!(back.print, s.print);
        let text = std::fs::read_to_string(&at).unwrap();
        assert!(text.contains("\"locked\"") && !text.contains("\"print\""), "{text}");
        assert!(!at.with_extension("part").exists());
        let names: Vec<String> = std::fs::read_dir(at.parent().unwrap()).unwrap().flatten().map(|e| e.file_name().to_string_lossy().to_string()).collect();
        assert_eq!(names, ["voiceprint.json"], "nothing else left behind");
        crate::vault::reset_session();
        assert!(matches!(read(&at), Found::Print(_)));

        // Without a credential store the open file isn't used, and stays for later.
        let at2 = temp("migrate-away");
        std::fs::write(&at2, old.to_string()).unwrap();
        store::set_available(false);
        assert!(matches!(read(&at2), Found::StoreAway));
        store::set_available(true);
        let _ = std::fs::remove_dir_all(at.parent().unwrap());
        let _ = std::fs::remove_dir_all(at2.parent().unwrap());
    }

    /// Forgetting shreds the file and deletes the key.
    #[test]
    fn remove_deletes_file_and_key() {
        store::set_available(true);
        let at = temp("remove");
        write(&at, &sample()).unwrap();
        assert!(store::peek(KEY_ENTRY).is_some());
        remove(&at);
        assert!(!at.exists());
        assert!(store::peek(KEY_ENTRY).is_none());
        let _ = std::fs::remove_dir_all(at.parent().unwrap());
    }
}

//! Panoram's downloads: the speech model, Pano's voice, and anything later. One downloader for all of them.
//!
//! Each file's SHA-256 is fixed in Panoram's code, so only that exact file is ever used, wherever
//! it came from. Sources are tried in order (Projord's download server first, then Hugging Face),
//! and a source that's down, or gives a wrong or cut-off file, moves on to the next.
//!
//! A source folder may hold `manifest.json` (scripts/upload-parts.py writes it): each file's size
//! and SHA-256, and for files over 256 MB the parts it's split into, each with its own size and
//! SHA-256. Parts are kept as they finish and checked again before joining, so a download that
//! stops (Panoram closed, the connection dropped) carries on from the last finished part. The
//! joined file is checked against the SHA-256 in the code before it's used. A source without a
//! manifest (Hugging Face) gives each file whole.
//!
//! What was checked is remembered beside the files (`.checked.json`: size, time and SHA-256), so
//! a file is downloaded again only when the SHA-256 Panoram wants changes. A file the full build
//! carries (bundle.rs) is copied from there instead of downloaded.
//!
//! The orb (plan part P) asks [`now`] what's downloading; [`on_change`] wakes it.

use anyhow::{anyhow, bail, Context, Result};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

/// One file to have on this computer.
#[derive(Clone, Debug)]
pub struct File {
    /// Its name in the source folder and the manifest.
    pub name: String,
    /// Where it goes.
    pub to: PathBuf,
    /// The whole file's SHA-256 (lowercase hex), from Panoram's code. Always set: a file without
    /// one is never downloaded.
    pub sha256: String,
    /// One of Projord's own models: locked on this computer once checked (own_models.rs).
    pub locked: bool,
}

impl File {
    pub fn new(name: &str, to: impl Into<PathBuf>, sha256: &str) -> File {
        File { name: name.to_string(), to: to.into(), sha256: sha256.to_lowercase(), locked: false }
    }

    /// Kept locked on this computer (own_models.rs): for Projord's own models.
    pub fn locked(mut self) -> File {
        self.locked = true;
        self
    }
}

/// What's downloading right now, all downloads together.
#[derive(Clone, Debug, PartialEq)]
pub struct Progress {
    /// What it is, as Pano says it ("Pano's voice", "the speech model"); the latest one started
    /// when several run at once.
    pub what: String,
    /// Bytes done and in all (`total` is 0 until a size is known).
    pub done: u64,
    pub total: u64,
}

impl Progress {
    /// 0 to 100, when the size is known.
    pub fn percent(&self) -> Option<u64> {
        (self.total > 0).then(|| (self.done * 100 / self.total).min(100))
    }
}

/// What's downloading now, or None when nothing is (tests).
#[cfg(test)]
fn now() -> Option<Progress> {
    let jobs = JOBS.lock().ok()?;
    let last = jobs.last()?;
    Some(Progress { what: last.what.clone(), done: last.done.load(Ordering::Relaxed), total: last.total.load(Ordering::Relaxed) })
}

/// Called (from the downloading thread) when a download starts, ends, or moves on by about 1%.
/// Set once, by the window, to wake itself (`ctx.request_repaint()`).
pub fn on_change(f: impl Fn() + Send + Sync + 'static) {
    let _ = WAKE.set(Box::new(f));
}

static WAKE: OnceLock<Box<dyn Fn() + Send + Sync>> = OnceLock::new();
static JOBS: Mutex<Vec<Arc<Job>>> = Mutex::new(Vec::new());

fn wake() {
    if let Some(f) = WAKE.get() {
        f();
    }
}

struct Job {
    what: String,
    done: AtomicU64,
    total: AtomicU64,
}

/// Registered while a download runs; gone (and the orb told) when dropped.
struct Shown<'a> {
    job: Arc<Job>,
    report: &'a dyn Fn(&Progress),
    /// The orb splits into six while a real download runs (part P, orb.rs).
    _orb: Option<crate::orb::Activity>,
    /// Its place in the progress widget's list (transfers.rs), unless quiet.
    transfer: Option<crate::transfers::Transfer>,
}

impl<'a> Shown<'a> {
    fn new(what: &str, quiet: bool, report: &'a dyn Fn(&Progress)) -> Shown<'a> {
        let job = Arc::new(Job { what: what.to_string(), done: 0.into(), total: 0.into() });
        if let Ok(mut j) = JOBS.lock() {
            j.push(job.clone());
        }
        wake();
        Shown { job, report, _orb: (!quiet).then(crate::orb::transfer), transfer: (!quiet).then(|| crate::transfers::start(what)) }
    }

    fn add_total(&self, n: u64) {
        self.job.total.fetch_add(n, Ordering::Relaxed);
        if let Some(t) = &self.transfer {
            t.add_total(n);
        }
    }

    fn add_done(&self, n: u64) {
        let before = self.job.done.fetch_add(n, Ordering::Relaxed);
        if let Some(t) = &self.transfer {
            t.add(n);
        }
        let total = self.job.total.load(Ordering::Relaxed);
        let t = total.max(1);
        if (before + n) * 100 / t != before * 100 / t {
            wake();
            (self.report)(&Progress { what: self.job.what.clone(), done: before + n, total });
        }
    }
}

impl Drop for Shown<'_> {
    fn drop(&mut self) {
        if let Ok(mut j) = JOBS.lock() {
            j.retain(|x| !Arc::ptr_eq(x, &self.job));
        }
        wake();
    }
}

/// Stopped on purpose (turned off, "never mind"): no other source is tried.
#[derive(Debug)]
pub struct Cancelled;

impl std::fmt::Display for Cancelled {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("the download was stopped")
    }
}

impl std::error::Error for Cancelled {}

pub fn is_cancelled(e: &anyhow::Error) -> bool {
    e.chain().any(|c| c.is::<Cancelled>())
}

#[derive(Deserialize, Clone, Debug)]
struct Manifest {
    files: Vec<Entry>,
}

#[derive(Deserialize, Clone, Debug)]
struct Entry {
    name: String,
    size: u64,
    sha256: String,
    #[serde(default)]
    parts: Vec<Part>,
}

#[derive(Deserialize, Clone, Debug)]
struct Part {
    name: String,
    size: u64,
    sha256: String,
}

fn agent() -> ureq::Agent {
    ureq::Agent::config_builder()
        .timeout_connect(Some(Duration::from_secs(15)))
        .timeout_recv_response(Some(Duration::from_secs(30)))
        .build()
        .into()
}

/// Makes sure every file is on this computer and checked, downloading what isn't from the first
/// of `sources` (folder addresses) that has it. `what` names them for the orb and the bar.
/// Setting `cancel` stops it; finished parts are kept for next time. `report` hears each 1%
/// (for the bar's line), on this thread.
pub fn get(what: &str, sources: &[&str], files: &[File], cancel: &AtomicBool, report: &dyn Fn(&Progress)) -> Result<()> {
    let mut missing = vec![];
    for f in files {
        if !is_checked(f) && !from_bundle(f) {
            missing.push(f);
        }
    }
    if missing.is_empty() {
        return Ok(());
    }
    if let Some(f) = missing.iter().find(|f| !is_sha256(&f.sha256)) {
        bail!("{} has no SHA-256 in Panoram's code", f.name);
    }
    let mut shown = Shown::new(what, false, report);
    let got = get_missing(&missing, sources, cancel, &shown);
    // The progress widget shows how it ended: done, failed, or (stopped on purpose) nothing.
    match (&got, shown.transfer.take()) {
        (Ok(()), Some(t)) => t.finish(),
        (Err(e), Some(t)) if !is_cancelled(e) => t.fail(),
        _ => {}
    }
    got
}

fn get_missing(missing: &[&File], sources: &[&str], cancel: &AtomicBool, shown: &Shown) -> Result<()> {
    let agent = agent();
    let mut manifests: HashMap<&str, Option<Manifest>> = HashMap::new();
    // The sizes, from the first manifest that has each file, so the progress is right from the
    // start.
    let mut counted = vec![false; missing.len()];
    // Only sources that may be contacted now (gate.rs).
    let sources: Vec<&str> = sources.iter().copied().filter(|s| crate::gate::check(s).is_ok()).collect();
    let sources = &sources[..];
    for src in sources {
        let m = manifests.entry(src).or_insert_with(|| manifest(&agent, src));
        for (i, f) in missing.iter().enumerate() {
            if let Some(e) = m.as_ref().and_then(|m| entry(m, f)).filter(|_| !counted[i]) {
                shown.add_total(e.size);
                counted[i] = true;
            }
        }
    }
    for (i, f) in missing.iter().enumerate() {
        let mut last = anyhow!("no source has {}", f.name);
        let mut ok = false;
        for src in sources {
            if cancel.load(Ordering::Relaxed) {
                return Err(Cancelled.into());
            }
            let m = manifests.get(src).cloned().flatten();
            let result = match m.as_ref().and_then(|m| entry(m, f)) {
                Some(e) if !e.parts.is_empty() => in_parts(&agent, src, f, &e, shown, cancel),
                _ => whole(&agent, src, f, shown, !counted[i], cancel),
            };
            match result {
                Ok(()) => {
                    ok = true;
                    break;
                }
                Err(e) if is_cancelled(&e) => return Err(e),
                Err(e) => {
                    crate::logs::append("download", &format!("{}: {e:#}", f.name));
                    last = e;
                }
            }
        }
        if !ok {
            return Err(last);
        }
        // Parts kept from a source that failed aren't needed now.
        let _ = std::fs::remove_dir_all(parts_dir(&f.to));
        if f.locked {
            crate::own_models::lock(&f.to)?;
        }
        remember(f)?;
    }
    Ok(())
}

fn manifest(agent: &ureq::Agent, src: &str) -> Option<Manifest> {
    let mut r = agent.get(&format!("{src}/manifest.json")).call().ok()?;
    r.body_mut().read_json().ok()
}

/// The manifest's entry for this file, if it's the file Panoram wants and every part has a safe
/// name and a SHA-256. A manifest comes from the server, so its part names are kept to plain
/// file names: they become paths in the parts folder and addresses on the source.
fn entry(m: &Manifest, f: &File) -> Option<Entry> {
    m.files
        .iter()
        .find(|e| e.name == f.name && e.sha256.eq_ignore_ascii_case(&f.sha256))
        .filter(|e| e.parts.iter().all(|p| safe_name(&p.name) && is_sha256(&p.sha256)))
        .cloned()
}

/// A plain file name: letters, digits, '.', '_' and '-', not "." or "..", at most 200 long.
fn safe_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 200
        && name != "."
        && !name.contains("..")
        && name.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
}

fn is_sha256(s: &str) -> bool {
    s.len() == 64 && s.bytes().all(|b| b.is_ascii_hexdigit())
}

/// Bytes as lowercase hex, two digits each: how Panoram writes every fingerprint.
pub fn hex(bytes: &[u8]) -> String {
    use std::fmt::Write as _;
    let mut out = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        let _ = write!(out, "{b:02x}");
    }
    out
}

fn sha_of(path: &Path) -> Result<String> {
    let mut f = std::fs::File::open(path)?;
    let mut h = Sha256::new();
    std::io::copy(&mut f, &mut h)?;
    Ok(hex(&h.finalize()))
}

/// Streams `url` into `to`, returning its size and SHA-256. `counted`: add its size to the total
/// once known (when no manifest gave it).
fn stream(agent: &ureq::Agent, url: &str, to: &Path, shown: &Shown, counted: bool, cancel: &AtomicBool) -> Result<(u64, String)> {
    let resp = agent.get(url).call().map_err(|e| anyhow!("{url}: {e}"))?;
    let length: Option<u64> = resp.headers().get("content-length").and_then(|v| v.to_str().ok()).and_then(|v| v.parse().ok());
    if counted {
        shown.add_total(length.unwrap_or(0));
    }
    let mut reader = resp.into_body().into_with_config().limit(u64::MAX).reader();
    let mut out = std::fs::File::create(to).with_context(|| format!("creating {}", to.display()))?;
    let mut buf = vec![0u8; 1 << 16];
    let mut h = Sha256::new();
    let mut n_total = 0u64;
    loop {
        if cancel.load(Ordering::Relaxed) {
            drop(out);
            let _ = std::fs::remove_file(to);
            return Err(Cancelled.into());
        }
        let n = match reader.read(&mut buf) {
            Ok(n) => n,
            Err(e) => {
                drop(out);
                let _ = std::fs::remove_file(to);
                return Err(anyhow!("{url}: {e}"));
            }
        };
        if n == 0 {
            break;
        }
        out.write_all(&buf[..n])?;
        h.update(&buf[..n]);
        n_total += n as u64;
        shown.add_done(n as u64);
    }
    out.sync_all()?;
    if let Some(l) = length.filter(|l| *l != n_total) {
        let _ = std::fs::remove_file(to);
        bail!("{url} was cut off ({n_total} of {l} bytes)");
    }
    Ok((n_total, hex(&h.finalize())))
}

fn tmp_of(to: &Path) -> PathBuf {
    let mut s = to.as_os_str().to_owned();
    s.push(".download");
    PathBuf::from(s)
}

fn parts_dir(to: &Path) -> PathBuf {
    let mut s = to.as_os_str().to_owned();
    s.push(".parts");
    PathBuf::from(s)
}

fn whole(agent: &ureq::Agent, src: &str, f: &File, shown: &Shown, counted: bool, cancel: &AtomicBool) -> Result<()> {
    if let Some(d) = f.to.parent() {
        std::fs::create_dir_all(d)?;
    }
    let tmp = tmp_of(&f.to);
    let url = format!("{src}/{}", f.name);
    let (_, got) = stream(agent, &url, &tmp, shown, counted, cancel)?;
    if got != f.sha256 {
        let _ = std::fs::remove_file(&tmp);
        bail!("{url} isn't the expected file (SHA-256 {got})");
    }
    std::fs::rename(&tmp, &f.to)?;
    Ok(())
}

fn in_parts(agent: &ureq::Agent, src: &str, f: &File, e: &Entry, shown: &Shown, cancel: &AtomicBool) -> Result<()> {
    let dir = parts_dir(&f.to);
    std::fs::create_dir_all(&dir)?;
    for p in &e.parts {
        // entry() already refused unsafe names; checked again where the path is made.
        if !safe_name(&p.name) {
            bail!("{src}: unsafe part name in the manifest");
        }
        let path = dir.join(&p.name);
        if path.parent() != Some(dir.as_path()) {
            bail!("{src}: part {} isn't inside the parts folder", p.name);
        }
        // A part kept from before: checked again, and used if it's still right.
        if std::fs::metadata(&path).is_ok_and(|m| m.len() == p.size) && sha_of(&path)? == p.sha256.to_lowercase() {
            shown.add_done(p.size);
            continue;
        }
        let _ = std::fs::remove_file(&path);
        let url = format!("{src}/{}", p.name);
        let tmp = tmp_of(&path);
        // A wrong part is tried once more from this source before moving on.
        let mut tries = 0;
        loop {
            tries += 1;
            let (_, got) = stream(agent, &url, &tmp, shown, false, cancel)?;
            if got == p.sha256.to_lowercase() {
                break;
            }
            let _ = std::fs::remove_file(&tmp);
            if tries >= 2 {
                bail!("{url} isn't the expected part (SHA-256 {got})");
            }
            crate::logs::append("download", &format!("{url} isn't the expected part; trying again"));
        }
        std::fs::rename(&tmp, &path)?;
    }
    // Join them, checking the whole file as it's written.
    let tmp = tmp_of(&f.to);
    let mut out = std::fs::File::create(&tmp)?;
    let mut h = Sha256::new();
    for p in &e.parts {
        let mut part = std::fs::File::open(dir.join(&p.name))?;
        let mut buf = vec![0u8; 1 << 16];
        loop {
            let n = part.read(&mut buf)?;
            if n == 0 {
                break;
            }
            h.update(&buf[..n]);
            out.write_all(&buf[..n])?;
        }
        // Gone once joined, so the disk never holds the file twice over (a join that's cut off
        // starts again from the download).
        drop(part);
        let _ = std::fs::remove_file(dir.join(&p.name));
    }
    out.sync_all()?;
    drop(out);
    let got = hex(&h.finalize());
    if got != f.sha256 {
        // Every part matched the manifest, but together they're the wrong file: the manifest is
        // wrong, so none of them can be trusted.
        let _ = std::fs::remove_file(&tmp);
        let _ = std::fs::remove_dir_all(&dir);
        bail!("{src}: the parts of {} join to the wrong file (SHA-256 {got})", f.name);
    }
    std::fs::rename(&tmp, &f.to)?;
    let _ = std::fs::remove_dir_all(&dir);
    Ok(())
}

/// What was checked, beside the files: name -> size, modified time and SHA-256.
#[derive(Serialize, Deserialize, Default)]
struct Checked(HashMap<String, Seen>);

#[derive(Serialize, Deserialize, Clone, PartialEq, Debug)]
struct Seen {
    size: u64,
    modified: u64,
    sha256: String,
}

const CHECKED: &str = ".checked.json";

fn seen(path: &Path) -> Option<(u64, u64)> {
    let m = std::fs::metadata(path).ok()?;
    let modified = m.modified().ok()?.duration_since(std::time::UNIX_EPOCH).ok()?.as_secs();
    Some((m.len(), modified))
}

fn load_checked(dir: &Path) -> Checked {
    std::fs::read(dir.join(CHECKED)).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default()
}

fn key(f: &File) -> String {
    f.to.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()
}

/// The file is there and is the one wanted. A file that's there but was never checked (from an
/// older Panoram) is checked now, once.
pub fn is_checked(f: &File) -> bool {
    let Some((size, modified)) = seen(&f.to) else { return false };
    if f.sha256.is_empty() {
        return true;
    }
    let dir = f.to.parent().unwrap_or(Path::new("."));
    let record = load_checked(dir);
    if let Some(s) = record.0.get(&key(f)) {
        if s.size == size && s.modified == modified {
            if s.sha256 == f.sha256 && f.locked && !crate::own_models::is_locked(&f.to) {
                // Checked before locking came in: locked now, if this computer has a key.
                if crate::own_models::lock(&f.to).is_ok() && crate::own_models::is_locked(&f.to) {
                    return remember(f).is_ok();
                }
            }
            return s.sha256 == f.sha256;
        }
    }
    let sha = if f.locked { crate::own_models::sha256(&f.to) } else { sha_of(&f.to) };
    match sha {
        // One of Projord's own models from before locking is locked now.
        Ok(sha) if sha == f.sha256 => (!f.locked || crate::own_models::lock(&f.to).is_ok()) && remember(f).is_ok(),
        _ => false,
    }
}

/// Notes the file as checked. Only called once its SHA-256 matched.
fn remember(f: &File) -> Result<()> {
    let Some((size, modified)) = seen(&f.to) else { bail!("{} is missing", f.to.display()) };
    if f.sha256.is_empty() {
        return Ok(());
    }
    let dir = f.to.parent().unwrap_or(Path::new("."));
    let mut record = load_checked(dir);
    record.0.insert(key(f), Seen { size, modified, sha256: f.sha256.clone() });
    std::fs::write(dir.join(CHECKED), serde_json::to_vec_pretty(&record)?)?;
    Ok(())
}

/// Copies the file from the full build, if it carries this one.
fn from_bundle(f: &File) -> bool {
    if f.sha256.is_empty() {
        return false;
    }
    let _shown = Shown::new("", true, &|_| {});
    match crate::bundle::copy_out(&f.sha256, &f.to) {
        Ok(true) => (!f.locked || crate::own_models::lock(&f.to).is_ok()) && remember(f).is_ok(),
        Ok(false) => false,
        Err(e) => {
            crate::logs::append("download", &format!("{} from the full build: {e:#}", f.name));
            false
        }
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use std::net::TcpListener;
    use std::sync::atomic::AtomicUsize;

    /// A small web server for the tests: path -> body; anything else is a 404. Counts requests.
    pub(crate) struct Server {
        pub url: String,
        pub hits: Arc<Mutex<Vec<String>>>,
    }

    pub(crate) fn serve(files: HashMap<String, Vec<u8>>) -> Server {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let hits = Arc::new(Mutex::new(vec![]));
        let h = hits.clone();
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let Ok(mut s) = stream else { continue };
                let mut buf = vec![0u8; 8192];
                let mut got = vec![];
                while !got.windows(4).any(|w| w == b"\r\n\r\n") {
                    match s.read(&mut buf) {
                        Ok(0) | Err(_) => break,
                        Ok(n) => got.extend_from_slice(&buf[..n]),
                    }
                }
                let req = String::from_utf8_lossy(&got);
                let path = req.split_whitespace().nth(1).unwrap_or("/").to_string();
                h.lock().unwrap().push(path.clone());
                let (status, body) = match files.get(&path) {
                    Some(b) => ("200 OK", b.clone()),
                    None => ("404 Not Found", b"not here".to_vec()),
                };
                let _ = write!(s, "HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", body.len());
                let _ = s.write_all(&body);
            }
        });
        Server { url, hits }
    }

    pub(crate) fn sha(b: &[u8]) -> String {
        let mut h = Sha256::new();
        h.update(b);
        hex(&h.finalize())
    }

    static N: AtomicUsize = AtomicUsize::new(0);

    pub(crate) fn temp() -> PathBuf {
        let d = std::env::temp_dir().join(format!("panoram-fetch-{}-{}", std::process::id(), N.fetch_add(1, Ordering::Relaxed)));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    /// A 1000-byte file in parts of 300, 300, 300 and 100, with its manifest, under `/m`.
    fn parted(data: &[u8], manifest_sha: Option<&str>) -> HashMap<String, Vec<u8>> {
        let mut files = HashMap::new();
        let mut parts = vec![];
        for (i, c) in data.chunks(300).enumerate() {
            let name = format!("big.bin.part-{i:03}");
            parts.push(serde_json::json!({ "name": name, "size": c.len(), "sha256": sha(c) }));
            files.insert(format!("/m/{name}"), c.to_vec());
        }
        let m = serde_json::json!({ "files": [{ "name": "big.bin", "size": data.len(),
            "sha256": manifest_sha.map(str::to_string).unwrap_or_else(|| sha(data)), "parts": parts }] });
        files.insert("/m/manifest.json".into(), serde_json::to_vec(&m).unwrap());
        files
    }

    fn data() -> Vec<u8> {
        (0..1000u32).map(|i| (i * 7 % 251) as u8).collect()
    }

    #[test]
    fn joins_parts_and_keeps_finished_ones() {
        let d = data();
        let server = serve(parted(&d, None));
        let dir = temp();
        let f = File::new("big.bin", dir.join("big.bin"), &sha(&d));
        // Two parts finished last time; the third was cut off.
        let kept = parts_dir(&f.to);
        std::fs::create_dir_all(&kept).unwrap();
        std::fs::write(kept.join("big.bin.part-000"), &d[..300]).unwrap();
        std::fs::write(kept.join("big.bin.part-001"), &d[300..600]).unwrap();
        std::fs::write(kept.join("big.bin.part-002"), &d[600..650]).unwrap();
        get("test", &[&format!("{}/m", server.url)], &[f.clone()], &AtomicBool::new(false), &|_| {}).unwrap();
        assert_eq!(std::fs::read(&f.to).unwrap(), d);
        let hits = server.hits.lock().unwrap().clone();
        assert_eq!(hits, ["/m/manifest.json", "/m/big.bin.part-002", "/m/big.bin.part-003"]);
        assert!(!kept.exists(), "the parts are gone once joined");
        // Checked and remembered: nothing is downloaded the second time.
        get("test", &[&format!("{}/m", server.url)], &[f.clone()], &AtomicBool::new(false), &|_| {}).unwrap();
        assert_eq!(server.hits.lock().unwrap().len(), 3);
        // A different SHA-256 wanted (the file was swapped): downloaded again.
        let mut other = d.clone();
        other[5] ^= 1;
        let server2 = serve(parted(&other, None));
        let f2 = File::new("big.bin", dir.join("big.bin"), &sha(&other));
        assert!(!is_checked(&f2));
        get("test", &[&format!("{}/m", server2.url)], &[f2.clone()], &AtomicBool::new(false), &|_| {}).unwrap();
        assert_eq!(std::fs::read(&f2.to).unwrap(), other);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Projord's own model is locked once it's checked, still counts as checked, and reads back
    /// whole; one from before locking is locked the next time it's checked.
    #[test]
    fn own_models_are_locked_once_checked() {
        crate::vault::reset_session();
        crate::vault::store::set_available(true);
        crate::computer_key::public_key().unwrap();
        let d = data();
        let server = serve(HashMap::from([("/m/own.bin".to_string(), d.clone())]));
        let dir = temp();
        let f = File::new("own.bin", dir.join("own.bin"), &sha(&d)).locked();
        get("test", &[&format!("{}/m", server.url)], &[f.clone()], &AtomicBool::new(false), &|_| {}).unwrap();
        assert!(crate::own_models::is_locked(&f.to));
        assert!(is_checked(&f));
        assert_eq!(crate::own_models::read(&f.to).unwrap(), d);
        // From before locking: plain, with its check recorded.
        let old = File::new("old.bin", dir.join("old.bin"), &sha(&d));
        std::fs::write(&old.to, &d).unwrap();
        assert!(is_checked(&old));
        assert!(!crate::own_models::is_locked(&old.to));
        let old = old.locked();
        assert!(is_checked(&old));
        assert!(crate::own_models::is_locked(&old.to));
        assert!(is_checked(&old), "the new record holds");
        crate::computer_key::delete();
    }

    #[test]
    fn a_bad_part_moves_on_to_the_next_source() {
        let d = data();
        let mut bad = parted(&d, None);
        // Part 1 on the first server isn't what its manifest says.
        bad.insert("/m/big.bin.part-001".into(), vec![0u8; 300]);
        let first = serve(bad);
        // The second has the file whole, like Hugging Face.
        let second = serve(HashMap::from([("/hf/big.bin".to_string(), d.clone())]));
        let dir = temp();
        let f = File::new("big.bin", dir.join("big.bin"), &sha(&d));
        get("test", &[&format!("{}/m", first.url), &format!("{}/hf", second.url)], &[f.clone()], &AtomicBool::new(false), &|_| {}).unwrap();
        assert_eq!(std::fs::read(&f.to).unwrap(), d);
        // The bad part was tried twice, then the next source.
        let hits = first.hits.lock().unwrap().clone();
        assert_eq!(hits.iter().filter(|h| h.ends_with("part-001")).count(), 2);
        assert!(!hits.iter().any(|h| h.ends_with("part-002")));
        assert_eq!(second.hits.lock().unwrap().clone(), ["/hf/manifest.json", "/hf/big.bin"]);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_bad_whole_file_is_refused() {
        let d = data();
        let dir = temp();
        // The manifest and its parts agree with each other, but join to a file other than the one
        // Panoram's code names: refused, and the parts dropped.
        let mut wrong = d.clone();
        wrong[999] ^= 1;
        let server = serve(parted(&wrong, Some(&sha(&d))));
        let f = File::new("big.bin", dir.join("big.bin"), &sha(&d));
        let e = get("test", &[&format!("{}/m", server.url)], &[f.clone()], &AtomicBool::new(false), &|_| {}).unwrap_err();
        assert!(format!("{e:#}").contains("wrong file"), "{e:#}");
        assert!(!f.to.exists() && !parts_dir(&f.to).exists() && !tmp_of(&f.to).exists());
        // A whole file with the wrong SHA-256 is refused too, and nothing is left behind.
        let server = serve(HashMap::from([("/hf/big.bin".to_string(), wrong.clone())]));
        let e = get("test", &[&format!("{}/hf", server.url)], &[f.clone()], &AtomicBool::new(false), &|_| {}).unwrap_err();
        assert!(format!("{e:#}").contains("isn't the expected file"), "{e:#}");
        assert!(!f.to.exists() && !tmp_of(&f.to).exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn falls_back_when_a_source_is_down() {
        let d = data();
        // Nothing listens here.
        let down = {
            let l = TcpListener::bind("127.0.0.1:0").unwrap();
            format!("http://{}", l.local_addr().unwrap())
        };
        let up = serve(HashMap::from([("/hf/big.bin".to_string(), d.clone())]));
        let dir = temp();
        let f = File::new("big.bin", dir.join("big.bin"), &sha(&d));
        get("test", &[&down, &format!("{}/hf", up.url)], &[f.clone()], &AtomicBool::new(false), &|_| {}).unwrap();
        assert_eq!(std::fs::read(&f.to).unwrap(), d);
        // Every source failing is an error naming the last reason.
        let g = File::new("other.bin", dir.join("other.bin"), &sha(b"x"));
        assert!(get("test", &[&down, &format!("{}/hf", up.url)], &[g], &AtomicBool::new(false), &|_| {}).is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A manifest's part names become paths and addresses: anything but a plain file name makes
    /// the manifest unusable, and the file comes whole from the source instead.
    #[test]
    fn part_names_stay_in_the_parts_folder() {
        for bad in ["../evil", "..", ".", "a/b", "a\\b", "C:x", "/etc/passwd", "x..y", "", "a b", "%2e%2e"] {
            assert!(!safe_name(bad), "{bad:?}");
        }
        for ok in ["big.bin.part-000", "model-f16.safetensors", "a_b.c"] {
            assert!(safe_name(ok), "{ok}");
        }
        let d = data();
        let mut files = parted(&d, None);
        let m = serde_json::json!({ "files": [{ "name": "big.bin", "size": d.len(), "sha256": sha(&d),
            "parts": [{ "name": "../../escaped", "size": d.len(), "sha256": sha(&d) }] }] });
        files.insert("/m/manifest.json".into(), serde_json::to_vec(&m).unwrap());
        files.insert("/m/big.bin".into(), d.clone());
        let server = serve(files);
        let dir = temp();
        let f = File::new("big.bin", dir.join("sub").join("big.bin"), &sha(&d));
        get("test", &[&format!("{}/m", server.url)], &[f.clone()], &AtomicBool::new(false), &|_| {}).unwrap();
        assert_eq!(std::fs::read(&f.to).unwrap(), d);
        assert!(!dir.join("escaped").exists() && !dir.join("sub").join("escaped").exists());
        assert_eq!(server.hits.lock().unwrap().clone(), ["/m/manifest.json", "/m/big.bin"]);
        // A file with no SHA-256 in the code is never downloaded.
        let g = File::new("big.bin", dir.join("g.bin"), "");
        assert!(get("test", &[&format!("{}/m", server.url)], &[g], &AtomicBool::new(false), &|_| {}).is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn stopping_tries_no_other_source() {
        let d = data();
        let server = serve(parted(&d, None));
        let dir = temp();
        let f = File::new("big.bin", dir.join("big.bin"), &sha(&d));
        let cancel = AtomicBool::new(true);
        let e = get("stopping", &[&format!("{}/m", server.url)], &[f.clone()], &cancel, &|_| {}).unwrap_err();
        assert!(is_cancelled(&e));
        // Not shown as downloading once it's stopped.
        assert!(now().is_none_or(|p| p.what != "stopping"));
        assert!(server.hits.lock().unwrap().iter().all(|h| h.ends_with("manifest.json")));
        let _ = std::fs::remove_dir_all(&dir);
    }
}

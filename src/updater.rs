//! Silent auto-update, like Discord's: Panoram asks Projord's download server
//! (builds.projord.com) for the latest release, or GitHub when that can't be reached, when it
//! starts, when Pano goes to sleep, and when the computer is locked or unlocked (at most once an
//! hour after the first). If it's newer, Panoram downloads it, checks it, and swaps it in place of
//! the running copy, which keeps running. The new version starts the next time Panoram opens, or
//! sooner while Pano is asleep: then the running copy starts the new one, asleep, and closes
//! ([`restart`]), so an update never cuts into a conversation. No prompts. If anything fails, the
//! current version keeps running and the next check tries again.
//!
//! What's checked, on both paths alike:
//! - The release list (`panoram-release.json`: tag, each file's name, size and SHA-256) carries an
//!   Ed25519 signature made offline with Projord's update key (scripts/sign-release.mjs); Panoram
//!   has the public half built in ([`UPDATE_KEYS`]) and uses nothing from a list it can't verify.
//! - The tag must be newer than this version: an old signed list can't roll Panoram back.
//! - Files come only over HTTPS, only from Projord's builds host or GitHub's release hosts, each
//!   redirect checked again; the file's size and SHA-256 must match the signed list.
//! - On macOS the new Panoram.app must also carry PROJORD LLC's Developer ID signature (team
//!   [`TEAM_ID`]) and pass Gatekeeper before it's swapped in.
//!
//! A build with no update key (until the launch key is set) never updates.
//!
//! Skipped in debug builds and when `PANORAM_NO_UPDATE=1` is set.

use anyhow::{anyhow, bail, Context, Result};
use base64::Engine as _;
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

/// Started by an older copy after it installed this version ([`restart`]): this copy closes that
/// one, then starts asleep.
pub const UPDATED: &str = "--updated";
/// The least time between checks after the first, however often the events that ask come.
const RECHECK: Duration = Duration::from_secs(60 * 60);
/// A check is running.
static CHECKING: AtomicBool = AtomicBool::new(false);
/// When the last check started.
static LAST: Mutex<Option<Instant>> = Mutex::new(None);
/// Where the new version was put: the program (Windows, Linux) or Panoram.app (macOS), read
/// before the running copy was moved aside.
static INSTALLED_AT: OnceLock<PathBuf> = OnceLock::new();

/// The latest release on Projord's download server: { "tag", "release", "signature", "files",
/// "downloads" }, written by the release workflow after the files it lists. `release` is the
/// signed release list's exact text and `signature` its signature (base64); `files` and
/// `downloads` are what Panoram before the signed lists and the website read.
const OWN_LATEST: &str = "https://builds.projord.com/panoram/latest.json";
/// Where each release's own files are on Projord's server.
const OWN_FILES: &str = "https://builds.projord.com/panoram";
/// The same release on GitHub, when Projord's server can't be reached.
const LATEST: &str = "https://api.github.com/repos/PROJORD-LLC/panoram/releases/latest";

/// Projord's update keys: Ed25519 public keys, base64 (32 bytes each). A release list signed by
/// any of them is trusted; more than one only while a key is being replaced. The private half is
/// kept offline and in the release workflow's `UPDATE_SIGNING_KEY` secret, never in a repository.
/// Made with scripts/sign-release.mjs.
const UPDATE_KEYS: &[&str] = &["s1+CTFPjgwbP07uwFZJa66xJWiz0cXZGkbJ6h4JZcHk="];

/// PROJORD LLC's Apple Developer team, whose Developer ID signs Panoram.app.
#[cfg(any(test, target_os = "macos"))]
const TEAM_ID: &str = "296A993S5C";

/// The signed release list and its signature, as release assets and in latest.json.
const RELEASE_LIST: &str = "panoram-release.json";
const RELEASE_SIG: &str = "panoram-release.json.sig";

/// The only hosts Panoram downloads updates from: Projord's builds host, and GitHub's API and
/// release file hosts (a GitHub download redirects to one of the last two).
const HOSTS: &[&str] =
    &["builds.projord.com", "api.github.com", "github.com", "objects.githubusercontent.com", "release-assets.githubusercontent.com"];

/// The release list and its signature, still unchecked, and where this platform's file is.
#[derive(Debug, PartialEq)]
struct Found {
    tag: String,
    url: String,
    list: Vec<u8>,
    signature: String,
}

/// This platform's file in a release list whose signature checked out.
#[derive(Debug, PartialEq)]
struct Release {
    tag: String,
    size: u64,
    sha256: String,
}

/// Reads Projord's latest.json. None for a release with no signed list.
fn from_own(v: &Value) -> Option<Found> {
    let tag = v["tag"].as_str().filter(|t| safe_tag(t))?.to_string();
    Some(Found {
        url: format!("{OWN_FILES}/{tag}/{UPDATE_ASSET}"), // gate: an address; get() checks it
        list: v["release"].as_str()?.as_bytes().to_vec(),
        signature: v["signature"].as_str()?.to_string(),
        tag,
    })
}

/// GitHub's latest release: its tag and the addresses of this platform's lighter build, the
/// release list and its signature. None while its files are still being attached, or for a
/// release with no signed list.
fn github_assets(release: &Value) -> Option<(String, String, String, String)> {
    let assets = release["assets"].as_array()?;
    let url = |name: &str| -> Option<String> {
        assets.iter().find(|a| a["name"] == name)?["browser_download_url"].as_str().map(str::to_string)
    };
    let tag = release["tag_name"].as_str().filter(|t| safe_tag(t))?.to_string();
    Some((tag, url(UPDATE_ASSET)?, url(RELEASE_LIST)?, url(RELEASE_SIG)?))
}

/// The latest release: from Projord's server, or from GitHub when that fails.
fn latest(agent: &ureq::Agent) -> Result<Option<Found>> {
    let own = crate::gate::check(OWN_LATEST)
        .and_then(|_| get(agent, OWN_LATEST, None))
        .and_then(|mut r| r.body_mut().with_config().limit(1 << 20).read_json::<Value>().map_err(anyhow::Error::from));
    match own {
        Ok(v) => return Ok(from_own(&v)),
        Err(e) => log(&format!("Projord's download server: {e:#}; asking GitHub")),
    }
    let release: Value =
        get(agent, LATEST, Some("application/vnd.github+json"))?.body_mut().with_config().limit(1 << 20).read_json()?;
    let Some((tag, url, list_url, sig_url)) = github_assets(&release) else {
        return Ok(None);
    };
    let small = |u: &str| -> Result<Vec<u8>> {
        Ok(get(agent, u, None)?.body_mut().with_config().limit(1 << 20).read_to_vec()?)
    };
    let list = small(&list_url)?;
    let signature = String::from_utf8(small(&sig_url)?).context("the signature isn't text")?;
    Ok(Some(Found { tag, url, list, signature }))
}

/// Checks the release list's signature against `keys`, then reads this platform's `asset` from it.
fn verify(list: &[u8], signature: &str, keys: &[&str], asset: &str) -> Result<Release> {
    let b64 = base64::engine::general_purpose::STANDARD;
    let sig = b64.decode(signature.trim()).context("the signature isn't base64")?;
    let signed = keys.iter().any(|k| {
        b64.decode(k).is_ok_and(|pk| crate::sign::verify_bytes(list, &sig, &pk))
    });
    if !signed {
        bail!("the release list isn't signed with Projord's update key");
    }
    let v: Value = serde_json::from_slice(list).context("reading the release list")?;
    if v["app"] != "panoram" {
        bail!("the release list isn't Panoram's");
    }
    let tag = v["tag"].as_str().filter(|t| safe_tag(t)).ok_or_else(|| anyhow!("the release list has no tag"))?;
    let f = &v["files"][asset];
    let size = f["size"].as_u64().filter(|n| *n > 0).ok_or_else(|| anyhow!("the release list has no size for {asset}"))?;
    let sha256 = f["sha256"]
        .as_str()
        .filter(|h| h.len() == 64 && h.bytes().all(|b| b.is_ascii_hexdigit()))
        .ok_or_else(|| anyhow!("the release list has no SHA-256 for {asset}"))?
        .to_lowercase();
    Ok(Release { tag: tag.to_string(), size, sha256 })
}

/// A tag as the release workflow makes them ("v1.2.3", maybe "-beta.1"): safe in an address.
fn safe_tag(t: &str) -> bool {
    t.len() <= 40 && t.starts_with('v') && t.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-' | b'+'))
}

/// Ok when `url` is HTTPS on one of [`HOSTS`], on the usual port, with no user name.
fn allowed(url: &str) -> Result<()> {
    let uri: ureq::http::Uri = url.parse().with_context(|| format!("not an address: {url}"))?;
    let authority = uri.authority().ok_or_else(|| anyhow!("no host in {url}"))?;
    if uri.scheme_str() != Some("https") {
        bail!("{url} isn't HTTPS");
    }
    if authority.as_str().contains('@') || authority.port_u16().is_some_and(|p| p != 443) {
        bail!("{url} isn't a plain HTTPS address");
    }
    let host = authority.host().to_ascii_lowercase();
    if !HOSTS.contains(&host.as_str()) {
        bail!("{host} isn't one of Panoram's update hosts");
    }
    Ok(())
}

/// GETs `url`, following up to five redirects itself so each one is checked with [`allowed`].
fn get(agent: &ureq::Agent, url: &str, accept: Option<&str>) -> Result<ureq::http::Response<ureq::Body>> {
    let mut url = url.to_string();
    for _ in 0..6 {
        allowed(&url)?;
        crate::gate::check(&url)?;
        let mut req = agent.get(&url).header("User-Agent", "Panoram-updater");
        if let Some(a) = accept {
            req = req.header("Accept", a);
        }
        let resp = req.call().with_context(|| format!("{url}"))?;
        if !resp.status().is_redirection() {
            return Ok(resp);
        }
        url = resp
            .headers()
            .get("location")
            .and_then(|l| l.to_str().ok())
            .ok_or_else(|| anyhow!("{url} redirected nowhere"))?
            .to_string();
    }
    bail!("too many redirects")
}

/// The release file for this platform, as the release workflow names it.
const ASSET: &str = if cfg!(windows) {
    "Panoram.exe"
} else if cfg!(target_os = "macos") {
    "Panoram-macOS.zip"
} else {
    "Panoram-Linux-x86_64.tar.gz"
};
/// The lighter build of it on GitHub, without the speech model and voice.
const UPDATE_ASSET: &str = if cfg!(windows) {
    "Panoram-update.exe"
} else if cfg!(target_os = "macos") {
    "Panoram-macOS-update.zip"
} else {
    "Panoram-Linux-x86_64-update.tar.gz"
};

#[derive(Clone, Default, PartialEq, Debug)]
pub enum State {
    /// Checking, up to date, or the check failed: nothing to show.
    #[default]
    Idle,
    /// Downloading and installing this version.
    Installing(String),
    /// This version is installed; restart into it as soon as Panoram isn't busy.
    Ready(String),
}

#[derive(Clone)]
pub struct Updater {
    state: Arc<Mutex<State>>,
    ctx: eframe::egui::Context,
}

impl Updater {
    /// Starts the first check in the background; the window opens straight away.
    pub fn spawn(ctx: eframe::egui::Context) -> Updater {
        let u = Updater { state: Arc::new(Mutex::new(State::Idle)), ctx };
        let _ = std::thread::Builder::new().name("update leftovers".into()).spawn(remove_leftovers);
        u.check(true);
        u
    }

    /// Checks again, on an event that suits it (Pano went to sleep, the computer was locked or
    /// unlocked): skipped while a check runs, once a version is installed, and within [`RECHECK`]
    /// of the last one.
    pub fn check_again(&self) {
        self.check(false);
    }

    /// Checks now, outside [`RECHECK`]: a Projord server said this copy is too old (net.rs, which
    /// limits how often). Still skipped while a check runs and once a version is installed.
    pub fn check_now(&self) {
        self.check(true);
    }

    fn check(&self, first: bool) {
        if cfg!(debug_assertions) || std::env::var_os("PANORAM_NO_UPDATE").is_some_and(|v| v == "1") {
            return;
        }
        if matches!(self.state(), State::Ready(_)) {
            return;
        }
        {
            let mut last = LAST.lock().unwrap_or_else(|e| e.into_inner());
            if !first && last.is_some_and(|t| t.elapsed() < RECHECK) {
                return;
            }
            if CHECKING.swap(true, Ordering::SeqCst) {
                return;
            }
            *last = Some(Instant::now());
        }
        let (state, ctx) = (self.state.clone(), self.ctx.clone());
        let started = std::thread::Builder::new().name("updater".into()).spawn(move || {
            let set = |s: State| {
                if let Ok(mut g) = state.lock() {
                    *g = s;
                }
                ctx.request_repaint();
            };
            match update(&set) {
                Ok(Some(v)) => {
                    log(&format!("installed {v}"));
                    crate::telemetry::count_update(env!("CARGO_PKG_VERSION"), &v);
                    set(State::Ready(v))
                }
                Ok(None) => set(State::Idle),
                Err(e) => {
                    log(&format!("update failed: {e:#}"));
                    set(State::Idle);
                }
            }
            CHECKING.store(false, Ordering::SeqCst);
        });
        if started.is_err() {
            CHECKING.store(false, Ordering::SeqCst);
        }
    }

    pub fn state(&self) -> State {
        self.state.lock().map(|s| s.clone()).unwrap_or_default()
    }
}

/// Starts the installed version, asleep, which then closes this copy (`--quit`, link.rs).
/// Started at sign-in, the new copy is told so too, so it shows the same way. Only after an
/// install: Err otherwise, and when it can't be started.
pub fn restart() -> Result<()> {
    let at = INSTALLED_AT.get().ok_or_else(|| anyhow!("no version installed"))?;
    let mut args = vec![UPDATED.to_string()];
    if std::env::args().any(|a| a == crate::autostart::AT_SIGN_IN) {
        args.push(crate::autostart::AT_SIGN_IN.to_string());
    }
    // A Mac app is started through `open`, as Finder does (-n: this copy is still running).
    #[cfg(target_os = "macos")]
    let started = std::process::Command::new("/usr/bin/open").arg("-n").arg("-a").arg(at).arg("--args").args(&args).spawn();
    #[cfg(not(target_os = "macos"))]
    let started = std::process::Command::new(at).args(&args).spawn();
    started.with_context(|| format!("starting {}", at.display()))?;
    log("restarting into the installed version while asleep");
    Ok(())
}

/// Checks, downloads and installs. Returns the version installed, or None if already up to date.
fn update(set: &dyn Fn(State)) -> Result<Option<String>> {
    if UPDATE_KEYS.is_empty() {
        bail!("this build has no update key, so it doesn't update itself");
    }
    // Redirects are followed by get(), each checked; HTTPS only, redirects included.
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .https_only(true)
        .max_redirects(0)
        .timeout_connect(Some(Duration::from_secs(10)))
        .timeout_global(Some(Duration::from_secs(600)))
        .build()
        .into();
    // Right after a release is published, its files may still be on their way.
    let Some(found) = latest(&agent)? else {
        return Ok(None);
    };
    let release = verify(&found.list, &found.signature, UPDATE_KEYS, UPDATE_ASSET)?;
    if release.tag != found.tag {
        bail!("the release list is for {}, not {}", release.tag, found.tag);
    }
    let tag = release.tag.clone();
    let latest = tag.trim_start_matches('v');
    // Only newer: an older signed list can't take Panoram back to an older version.
    if !is_newer(latest, env!("CARGO_PKG_VERSION")) {
        return Ok(None);
    }
    // If this tag was already installed and we still report an older version, the release's
    // files are older than its tag says (Cargo.toml wasn't bumped). Don't loop on it.
    let marker = crate::config::app_dir().join("update-installed-tag");
    if std::fs::read_to_string(&marker).is_ok_and(|t| t.trim() == tag) {
        return Ok(None);
    }

    set(State::Installing(latest.to_string()));
    let dir = update_dir();
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir)?;
    let download = dir.join(ASSET);
    let got = download_to(&agent, &found.url, &download, release.size)?;
    if got.0 != release.size {
        bail!("download is {} bytes, expected {}", got.0, release.size);
    }
    if got.1 != release.sha256 {
        bail!("download checksum doesn't match the signed release list");
    }

    install(&download, &dir)?;
    std::fs::write(&marker, &tag)?;
    Ok(Some(latest.to_string()))
}

/// How much of the update has downloaded, and its size, in bytes (the progress widget shows it).
static DONE: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
static SIZE: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// How much of the update has downloaded, and its size, in bytes.
pub fn progress() -> (u64, u64) {
    (DONE.load(std::sync::atomic::Ordering::Relaxed), SIZE.load(std::sync::atomic::Ordering::Relaxed))
}

/// Streams the file to disk. Returns its size and SHA-256 (lowercase hex).
fn download_to(agent: &ureq::Agent, url: &str, path: &Path, size: u64) -> Result<(u64, String)> {
    DONE.store(0, std::sync::atomic::Ordering::Relaxed);
    SIZE.store(size, std::sync::atomic::Ordering::Relaxed);
    let resp = get(agent, url, None)?;
    let mut reader = resp.into_body().into_with_config().limit(u64::MAX).reader();
    let mut file = std::fs::File::create(path)?;
    let mut hasher = Sha256::new();
    let mut buf = vec![0u8; 64 * 1024];
    let mut total = 0u64;
    loop {
        let n = reader.read(&mut buf)?;
        if n == 0 {
            break;
        }
        total += n as u64;
        // Never more than the signed list says.
        if total > size {
            bail!("download is bigger than the release list says");
        }
        hasher.update(&buf[..n]);
        file.write_all(&buf[..n])?;
        DONE.store(total, std::sync::atomic::Ordering::Relaxed);
    }
    file.sync_all()?;
    let hex = crate::fetch::hex(&hasher.finalize());
    Ok((total, hex))
}

/// Puts the downloaded release in place of the running copy. The running process keeps working
/// from the old files until it restarts.
#[cfg(windows)]
fn install(download: &Path, _dir: &Path) -> Result<()> {
    let exe = std::env::current_exe()?;
    let _ = INSTALLED_AT.set(exe.clone());
    let old = exe.with_extension("exe.old");
    let _ = std::fs::remove_file(&old);
    // Windows won't overwrite a running .exe, but it will rename one.
    std::fs::rename(&exe, &old).context("moving the running copy aside")?;
    if let Err(e) = std::fs::copy(download, &exe) {
        let _ = std::fs::rename(&old, &exe);
        return Err(e).context("copying the new version in");
    }
    Ok(())
}

#[cfg(target_os = "macos")]
fn install(download: &Path, dir: &Path) -> Result<()> {
    let bundle = app_bundle().ok_or_else(|| anyhow::anyhow!("not running from Panoram.app"))?;
    let unpacked = dir.join("unpacked");
    run("ditto", &["-x", "-k", &download.to_string_lossy(), &unpacked.to_string_lossy()])?;
    let new = unpacked.join("Panoram.app");
    if !new.join("Contents/MacOS/Panoram").exists() {
        bail!("the download has no Panoram.app");
    }
    check_signature(&new)?;
    let _ = INSTALLED_AT.set(bundle.clone());
    let old = old_bundle(&bundle);
    let _ = std::fs::remove_dir_all(&old);
    std::fs::rename(&bundle, &old).context("moving the running copy aside")?;
    // A rename is instant; across volumes, copy instead.
    let placed = std::fs::rename(&new, &bundle)
        .or_else(|_| run("ditto", &[&new.to_string_lossy(), &bundle.to_string_lossy()]).map_err(std::io::Error::other));
    if let Err(e) = placed {
        let _ = std::fs::remove_dir_all(&bundle);
        let _ = std::fs::rename(&old, &bundle);
        return Err(e).context("moving the new version in");
    }
    Ok(())
}

#[cfg(all(unix, not(target_os = "macos")))]
fn install(download: &Path, dir: &Path) -> Result<()> {
    use std::os::unix::fs::PermissionsExt;
    let exe = std::env::current_exe()?;
    let unpacked = dir.join("unpacked");
    std::fs::create_dir_all(&unpacked)?;
    run("tar", &["-xzf", &download.to_string_lossy(), "-C", &unpacked.to_string_lossy()])?;
    let new = unpacked.join("Panoram/Panoram");
    // Copy next to the running program, then rename over it: atomic, and the running process
    // keeps its (now unlinked) file.
    let staged = exe.with_file_name(".Panoram.new");
    std::fs::copy(&new, &staged).context("copying the new version in")?;
    std::fs::set_permissions(&staged, std::fs::Permissions::from_mode(0o755))?;
    std::fs::rename(&staged, &exe).context("replacing the program")?;
    let _ = INSTALLED_AT.set(exe);
    Ok(())
}

/// The code requirement a new Panoram.app must meet: signed with a Developer ID Application
/// certificate (Apple's anchor, the Developer ID marks) issued to PROJORD LLC's team.
#[cfg(any(test, target_os = "macos"))]
fn requirement() -> String {
    format!(
        "=anchor apple generic and certificate 1[field.1.2.840.113635.100.6.2.6] exists \
         and certificate leaf[field.1.2.840.113635.100.6.1.13] exists and certificate leaf[subject.OU] = \"{TEAM_ID}\""
    )
}

/// Refuses a new Panoram.app that isn't intact and signed by PROJORD LLC's Developer ID, or that
/// Gatekeeper wouldn't open (not notarized).
#[cfg(target_os = "macos")]
fn check_signature(app: &Path) -> Result<()> {
    let path = app.to_string_lossy();
    run("codesign", &["--verify", "--deep", "--strict", "--test-requirement", &requirement(), &path])
        .context("the new Panoram.app isn't signed by Projord")?;
    run("spctl", &["--assess", "--type", "execute", &path]).context("Gatekeeper refuses the new Panoram.app")?;
    Ok(())
}

#[cfg(unix)]
fn run(cmd: &str, args: &[&str]) -> Result<()> {
    let status = std::process::Command::new(cmd).args(args).status()?;
    if !status.success() {
        bail!("{cmd} failed ({status})");
    }
    Ok(())
}

/// `update.log` in Panoram's data folder: one line per install or failure, to see why an update
/// didn't happen. Lines go after [`LOG_KEEP_SECS`] (13 months, as for every log Projord keeps).
fn log(line: &str) {
    let secs = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let path = crate::config::app_dir().join("update.log");
    if let Ok(old) = std::fs::read_to_string(&path) {
        let kept = recent_lines(&old, secs);
        if kept.len() != old.len() {
            let _ = std::fs::write(&path, kept);
        }
    }
    if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(path) {
        let _ = writeln!(f, "{secs} v{} {line}", env!("CARGO_PKG_VERSION"));
    }
}

/// How long update.log keeps a line: 13 months (396 days).
const LOG_KEEP_SECS: u64 = 396 * 24 * 3600;

/// The lines of update.log written in the last [`LOG_KEEP_SECS`] before `now` (each starts with
/// its time in seconds; a line without one goes).
fn recent_lines(text: &str, now: u64) -> String {
    text.lines()
        .filter(|l| {
            l.split(' ')
                .next()
                .and_then(|t| t.parse::<u64>().ok())
                .is_some_and(|t| now.saturating_sub(t) <= LOG_KEEP_SECS)
        })
        .map(|l| format!("{l}\n"))
        .collect()
}

/// The Panoram.app this program runs from, if it runs from one.
#[cfg(target_os = "macos")]
pub(crate) fn app_bundle() -> Option<PathBuf> {
    let exe = std::env::current_exe().ok()?;
    let bundle = exe.parent()?.parent()?.parent()?.to_path_buf();
    (bundle.extension()? == "app").then_some(bundle)
}

#[cfg(target_os = "macos")]
fn old_bundle(bundle: &Path) -> PathBuf {
    bundle.with_file_name(".Panoram-old.app")
}

/// Deletes the previous version's files, kept aside during the last update. The old process may
/// still be exiting, so try a few times.
fn remove_leftovers() {
    for _ in 0..10 {
        let mut pending = false;
        #[cfg(windows)]
        if let Ok(exe) = std::env::current_exe() {
            let old = exe.with_extension("exe.old");
            pending |= old.exists() && std::fs::remove_file(&old).is_err();
        }
        #[cfg(target_os = "macos")]
        if let Some(b) = app_bundle() {
            let old = old_bundle(&b);
            pending |= old.exists() && std::fs::remove_dir_all(&old).is_err();
        }
        if !pending {
            return;
        }
        std::thread::sleep(Duration::from_millis(500));
    }
}

fn update_dir() -> PathBuf {
    crate::config::app_dir().join("update")
}

/// Compares dotted version numbers ("0.10.0" > "0.9.3"). Pre-release suffixes are ignored.
pub(crate) fn is_newer(candidate: &str, current: &str) -> bool {
    let parse = |v: &str| -> Vec<u64> {
        v.split(['-', '+']).next().unwrap_or("").split('.').map(|p| p.parse().unwrap_or(0)).collect()
    };
    let (a, b) = (parse(candidate), parse(current));
    let n = a.len().max(b.len());
    for i in 0..n {
        let (x, y) = (a.get(i).copied().unwrap_or(0), b.get(i).copied().unwrap_or(0));
        if x != y {
            return x > y;
        }
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;
    use ring::signature::{Ed25519KeyPair, KeyPair};

    #[test]
    fn update_log_keeps_13_months() {
        let now = 2_000_000_000;
        let old = format!("{} v1 old\n{} v2 recent\nno time\n", now - LOG_KEEP_SECS - 1, now - 10);
        assert_eq!(recent_lines(&old, now), format!("{} v2 recent\n", now - 10));
        let fresh = format!("{} v2 recent\n", now - 10);
        assert_eq!(recent_lines(&fresh, now), fresh);
    }

    /// A test-only update key, made from a fixed seed. Never a real key: Projord's is made offline
    /// and only its public half is in the code.
    fn test_key(seed: u8) -> (Ed25519KeyPair, String) {
        let k = Ed25519KeyPair::from_seed_unchecked(&[seed; 32]).unwrap();
        let public = base64::engine::general_purpose::STANDARD.encode(k.public_key().as_ref());
        (k, public)
    }

    fn list(tag: &str) -> Vec<u8> {
        serde_json::to_vec(&serde_json::json!({ "app": "panoram", "tag": tag, "files": {
            UPDATE_ASSET: { "size": 40, "sha256": "AB".repeat(32) },
            ASSET: { "size": 500, "sha256": "cd".repeat(32) } } }))
        .unwrap()
    }

    fn sign(k: &Ed25519KeyPair, list: &[u8]) -> String {
        base64::engine::general_purpose::STANDARD.encode(k.sign(list).as_ref())
    }

    /// HTTPS works: asks GitHub for the latest release, as the update check does. Needs the
    /// internet: cargo test -- --ignored https.
    #[test]
    #[ignore]
    fn https_works() {
        let res = ureq::get(super::LATEST).header("User-Agent", "Panoram").call().expect("HTTPS request");
        assert_eq!(res.status(), 200);
    }

    #[test]
    fn only_a_signed_list_is_used() {
        let (k, public) = test_key(7);
        let (other, other_public) = test_key(8);
        let l = list("v0.5.0");
        let sig = sign(&k, &l);
        let r = verify(&l, &sig, &[&public], UPDATE_ASSET).unwrap();
        assert_eq!(r, Release { tag: "v0.5.0".into(), size: 40, sha256: "ab".repeat(32) });
        // Any of several keys (while one is replaced).
        assert!(verify(&l, &sig, &[&other_public, &public], UPDATE_ASSET).is_ok());
        // Another key, no key, a changed list or a broken signature: refused.
        assert!(verify(&l, &sign(&other, &l), &[&public], UPDATE_ASSET).is_err());
        assert!(verify(&l, &sig, &[], UPDATE_ASSET).is_err());
        let mut changed = l.clone();
        let at = changed.iter().position(|b| *b == b'4').unwrap();
        changed[at] = b'5';
        assert!(verify(&changed, &sig, &[&public], UPDATE_ASSET).is_err());
        assert!(verify(&l, "not base64!", &[&public], UPDATE_ASSET).is_err());
        // Signed, but not Panoram's, or without this platform's file.
        let foreign = serde_json::to_vec(&serde_json::json!({ "app": "other", "tag": "v0.5.0", "files": {} })).unwrap();
        assert!(verify(&foreign, &sign(&k, &foreign), &[&public], UPDATE_ASSET).is_err());
        assert!(verify(&l, &sig, &[&public], "Panoram-other.bin").is_err());
    }

    #[test]
    fn this_build_has_no_key_until_launch() {
        // Until the launch key is set, a release build never updates (update() refuses first).
        for k in UPDATE_KEYS {
            let pk = base64::engine::general_purpose::STANDARD.decode(k).unwrap();
            assert_eq!(pk.len(), 32, "an update key is 32 bytes");
        }
        if UPDATE_KEYS.is_empty() {
            let e = update(&|_| {}).unwrap_err();
            assert!(format!("{e:#}").contains("no update key"), "{e:#}");
        }
    }

    #[test]
    fn only_https_from_projord_or_github() {
        for ok in [
            "https://builds.projord.com/panoram/v1.0.0/Panoram-update.exe",
            "https://github.com/PROJORD-LLC/panoram/releases/download/v1.0.0/Panoram-update.exe",
            "https://release-assets.githubusercontent.com/github-production-release-asset/1/2?sp=r",
            "https://objects.githubusercontent.com/x",
            "https://BUILDS.projord.com:443/x",
        ] {
            assert!(allowed(ok).is_ok(), "{ok}");
        }
        for no in [
            "http://builds.projord.com/panoram/x",
            "https://evil.example/x",
            "https://builds.projord.com.evil.example/x",
            "https://user@builds.projord.com/x",
            "https://builds.projord.com:8443/x",
            "file:///C:/x",
            "builds.projord.com/x",
        ] {
            assert!(allowed(no).is_err(), "{no}");
        }
    }

    #[test]
    fn reads_projords_list_and_githubs_release_alike() {
        let (k, public) = test_key(7);
        let l = list("v0.5.0");
        let sig = sign(&k, &l);
        let own = serde_json::json!({ "tag": "v0.5.0", "release": String::from_utf8(l.clone()).unwrap(), "signature": sig,
            "files": { ASSET: { "url": "https://evil.example/x", "size": 10, "sha256": "00" } } });
        let a = from_own(&own).unwrap();
        // The address is made from the tag, never taken from the unsigned part of the file.
        assert_eq!(a.url, format!("https://builds.projord.com/panoram/v0.5.0/{UPDATE_ASSET}"));
        assert_eq!(verify(&a.list, &a.signature, &[&public], UPDATE_ASSET).unwrap().tag, "v0.5.0");
        // A release with no signed list, or an odd tag, is skipped.
        assert_eq!(from_own(&serde_json::json!({ "tag": "v0.5.0", "files": {} })), None);
        assert_eq!(from_own(&serde_json::json!({ "tag": "../x", "release": "{}", "signature": "" })), None);
        let asset = |name: &str| serde_json::json!({ "name": name, "browser_download_url": format!("https://github.com/x/{name}") });
        let gh = serde_json::json!({ "tag_name": "v0.5.0",
            "assets": [asset(ASSET), asset(UPDATE_ASSET), asset(RELEASE_LIST), asset(RELEASE_SIG)] });
        let (tag, url, list_url, sig_url) = github_assets(&gh).unwrap();
        assert_eq!(tag, "v0.5.0");
        // The lighter build, not the full one.
        assert_eq!(url, format!("https://github.com/x/{UPDATE_ASSET}"));
        assert!(list_url.ends_with(RELEASE_LIST) && sig_url.ends_with(RELEASE_SIG));
        // Files still being attached, or no signed list: skipped.
        assert_eq!(github_assets(&serde_json::json!({ "tag_name": "v0.5.0", "assets": [] })), None);
        let unsigned = serde_json::json!({ "tag_name": "v0.5.0", "assets": [asset(UPDATE_ASSET)] });
        assert_eq!(github_assets(&unsigned), None);
    }

    #[test]
    fn mac_requirement_names_projords_team() {
        let r = requirement();
        assert!(r.starts_with("=anchor apple generic"));
        assert!(r.contains("leaf[subject.OU] = \"296A993S5C\""));
        assert!(!r.contains('\n') && !r.contains("  "), "one line: {r}");
    }

    /// A list signed by scripts/sign-release.mjs checks out here: run the script with a test key
    /// (`node scripts/sign-release.mjs make-key <folder>`, then `sign`), then
    /// `PANORAM_RELEASE_DIR=<out folder> PANORAM_RELEASE_PUB=<key .pub text> cargo test --profile quick updater::tests::script_signature -- --ignored`
    #[test]
    #[ignore]
    fn script_signature() {
        let dir = PathBuf::from(std::env::var("PANORAM_RELEASE_DIR").unwrap());
        let public = std::env::var("PANORAM_RELEASE_PUB").unwrap();
        let l = std::fs::read(dir.join(RELEASE_LIST)).unwrap();
        let sig = std::fs::read_to_string(dir.join(RELEASE_SIG)).unwrap();
        let r = verify(&l, &sig, &[public.trim()], UPDATE_ASSET).unwrap();
        assert!(r.size > 0);
    }

    #[test]
    fn versions() {
        assert!(is_newer("0.3.0", "0.2.0"));
        assert!(is_newer("0.10.0", "0.9.9"));
        assert!(is_newer("1.0", "0.9.9"));
        assert!(!is_newer("0.2.0", "0.2.0"));
        assert!(!is_newer("0.1.9", "0.2.0"));
        assert!(!is_newer("", "0.2.0"));
    }
}

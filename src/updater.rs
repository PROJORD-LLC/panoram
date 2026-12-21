//! Silent auto-update, like Discord's: every start asks Projord's download server
//! (builds.projord.com) for the latest release, or GitHub when that can't be reached. If it's
//! newer, Panoram downloads it, checks its SHA-256 against the one the release lists, and swaps it
//! in place of the running copy, which keeps running: the new version starts the next time
//! Panoram opens. No prompts, and Panoram never closes itself to update. If anything fails, the current
//! version just keeps running and the next start tries again.
//!
//! Skipped in debug builds and when `PANORAM_NO_UPDATE=1` is set.

use anyhow::{bail, Context, Result};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

/// The latest release on Projord's download server: { "tag", "files": { name: { url, size,
/// sha256 } }, "downloads": ... }, written by the release workflow after the files it lists.
/// `files` lists the lighter build for updates under each platform's name; `downloads` the full
/// build the website offers, with the speech model and voice in it (bundle.rs).
const OWN_LATEST: &str = "https://builds.projord.com/panoram/latest.json";
/// The same release on GitHub, when Projord's server can't be reached.
const LATEST: &str = "https://api.github.com/repos/PROJORD-LLC/panoram/releases/latest";

/// A release's file for this platform: where to get it, its size and its SHA-256.
#[derive(Debug, PartialEq)]
struct Found {
    tag: String,
    url: String,
    size: u64,
    sha256: Option<String>,
}

/// Reads Projord's latest.json. None when this platform's file isn't listed yet.
fn from_own(v: &Value) -> Option<Found> {
    let f = &v["files"][ASSET];
    Some(Found {
        tag: v["tag"].as_str()?.to_string(),
        url: f["url"].as_str()?.to_string(),
        size: f["size"].as_u64().unwrap_or(0),
        sha256: f["sha256"].as_str().map(str::to_lowercase),
    })
}

/// Reads GitHub's latest release: the lighter build, or the full one for a release from before
/// there were two. None while its files are still being attached.
fn from_github(release: &Value) -> Option<Found> {
    let assets = release["assets"].as_array()?;
    let asset = assets.iter().find(|a| a["name"] == UPDATE_ASSET).or_else(|| assets.iter().find(|a| a["name"] == ASSET))?;
    Some(Found {
        tag: release["tag_name"].as_str()?.to_string(),
        url: asset["browser_download_url"].as_str()?.to_string(),
        size: asset["size"].as_u64().unwrap_or(0),
        sha256: asset["digest"].as_str().and_then(|d| d.strip_prefix("sha256:")).map(str::to_lowercase),
    })
}

/// The latest release: from Projord's server, or from GitHub when that fails.
fn latest(agent: &ureq::Agent) -> Result<Option<Found>> {
    let own = crate::gate::check(OWN_LATEST)
        .and_then(|_| agent.get(OWN_LATEST).header("User-Agent", "Panoram-updater").call().map_err(anyhow::Error::from))
        .and_then(|mut r| r.body_mut().read_json::<Value>().map_err(anyhow::Error::from));
    match own {
        Ok(v) => return Ok(from_own(&v)),
        Err(e) => log(&format!("Projord's download server: {e:#}; asking GitHub")),
    }
    let release: Value = agent
        .get(LATEST)
        .header("User-Agent", "Panoram-updater")
        .header("Accept", "application/vnd.github+json")
        .call()?
        .body_mut()
        .read_json()?;
    Ok(from_github(&release))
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
}

impl Updater {
    /// Starts the check in the background; the window opens straight away.
    pub fn spawn(ctx: eframe::egui::Context) -> Updater {
        let state = Arc::new(Mutex::new(State::Idle));
        let u = Updater { state: state.clone() };
        let _ = std::thread::Builder::new().name("updater".into()).spawn(move || {
            remove_leftovers();
            if cfg!(debug_assertions) || std::env::var_os("PANORAM_NO_UPDATE").is_some_and(|v| v == "1") {
                return;
            }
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
        });
        u
    }

    pub fn state(&self) -> State {
        self.state.lock().map(|s| s.clone()).unwrap_or_default()
    }
}

/// Checks, downloads and installs. Returns the version installed, or None if already up to date.
fn update(set: &dyn Fn(State)) -> Result<Option<String>> {
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .timeout_connect(Some(Duration::from_secs(10)))
        .timeout_global(Some(Duration::from_secs(600)))
        .build()
        .into();
    // Right after a release is published, its files may still be on their way.
    let Some(found) = latest(&agent)? else {
        return Ok(None);
    };
    let tag = found.tag.clone();
    let latest = tag.trim_start_matches('v');
    if !is_newer(latest, env!("CARGO_PKG_VERSION")) {
        return Ok(None);
    }
    // If this tag was already installed and we still report an older version, the release's
    // files are older than its tag says (Cargo.toml wasn't bumped). Don't loop on it.
    let marker = crate::config::app_dir().join("update-installed-tag");
    if std::fs::read_to_string(&marker).is_ok_and(|t| t.trim() == tag) {
        return Ok(None);
    }
    let (url, size, digest) = (found.url.as_str(), found.size, found.sha256.clone());

    set(State::Installing(latest.to_string()));
    let dir = update_dir();
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir)?;
    let download = dir.join(ASSET);
    let got = download_to(&agent, url, &download, size)?;
    if size > 0 && got.0 != size {
        bail!("download is {} bytes, expected {size}", got.0);
    }
    match digest {
        Some(want) if want != got.1 => bail!("download checksum doesn't match the release"),
        Some(_) => {}
        // Every release lists its checksum; never install an unverifiable file.
        None => bail!("the release has no checksum"),
    }

    install(&download, &dir)?;
    std::fs::write(&marker, &tag)?;
    Ok(Some(latest.to_string()))
}

/// Streams the file to disk. Returns its size and SHA-256 (lowercase hex).
/// How far the update's download is, 0 to 100 (shown in the bar while it runs).
static PERCENT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// How far the update's download is, 0 to 100.
pub fn percent() -> u64 {
    PERCENT.load(std::sync::atomic::Ordering::Relaxed)
}

fn download_to(agent: &ureq::Agent, url: &str, path: &Path, size: u64) -> Result<(u64, String)> {
    PERCENT.store(0, std::sync::atomic::Ordering::Relaxed);
    let mut resp = agent.get(url).header("User-Agent", "Panoram-updater").call()?;
    let mut reader = resp.body_mut().as_reader();
    let mut file = std::fs::File::create(path)?;
    let mut hasher = Sha256::new();
    let mut buf = vec![0u8; 64 * 1024];
    let mut total = 0u64;
    loop {
        let n = reader.read(&mut buf)?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
        file.write_all(&buf[..n])?;
        total += n as u64;
        if size > 0 {
            PERCENT.store((total * 100 / size).min(100), std::sync::atomic::Ordering::Relaxed);
        }
    }
    file.sync_all()?;
    let hex = hasher.finalize().iter().map(|b| format!("{b:02x}")).collect();
    Ok((total, hex))
}

/// Puts the downloaded release in place of the running copy. The running process keeps working
/// from the old files until it restarts.
#[cfg(windows)]
fn install(download: &Path, _dir: &Path) -> Result<()> {
    let exe = std::env::current_exe()?;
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
/// didn't happen.
fn log(line: &str) {
    let secs = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let path = crate::config::app_dir().join("update.log");
    if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(path) {
        let _ = writeln!(f, "{secs} v{} {line}", env!("CARGO_PKG_VERSION"));
    }
}

/// The Panoram.app this program runs from, if it runs from one.
#[cfg(target_os = "macos")]
fn app_bundle() -> Option<PathBuf> {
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
fn is_newer(candidate: &str, current: &str) -> bool {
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
    use super::{from_github, from_own, is_newer, ASSET};

    /// HTTPS works: asks GitHub for the latest release, as the update check does. Needs the
    /// internet: cargo test -- --ignored https.
    #[test]
    #[ignore]
    fn https_works() {
        let res = ureq::get(super::LATEST).header("User-Agent", "Panoram").call().expect("HTTPS request");
        assert_eq!(res.status(), 200);
    }

    #[test]
    fn reads_projords_list_and_githubs_release_alike() {
        let own = serde_json::json!({ "tag": "v0.5.0", "files": { ASSET: {
            "url": format!("https://builds.projord.com/panoram/v0.5.0/{ASSET}"), "size": 10, "sha256": "AB12" } } });
        let gh = serde_json::json!({ "tag_name": "v0.5.0", "assets": [{ "name": ASSET,
            "browser_download_url": format!("https://github.com/x/{ASSET}"), "size": 10, "digest": "sha256:AB12" }] });
        let a = from_own(&own).unwrap();
        let b = from_github(&gh).unwrap();
        assert_eq!((a.tag.as_str(), a.size, a.sha256.as_deref()), ("v0.5.0", 10, Some("ab12")));
        assert_eq!((b.tag.as_str(), b.size, b.sha256.as_deref()), ("v0.5.0", 10, Some("ab12")));
        assert!(a.url.starts_with("https://builds.projord.com/"));
        // A release whose file for this platform isn't up yet is skipped, not an error.
        assert_eq!(from_own(&serde_json::json!({ "tag": "v0.5.0", "files": {} })), None);
        assert_eq!(from_github(&serde_json::json!({ "tag_name": "v0.5.0", "assets": [] })), None);
        // The lighter build is picked over the full one.
        let both = serde_json::json!({ "tag_name": "v0.5.0", "assets": [
            { "name": ASSET, "browser_download_url": "https://github.com/x/full", "size": 500, "digest": "sha256:aa" },
            { "name": super::UPDATE_ASSET, "browser_download_url": "https://github.com/x/light", "size": 40, "digest": "sha256:bb" }] });
        assert_eq!(from_github(&both).unwrap().url, "https://github.com/x/light");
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

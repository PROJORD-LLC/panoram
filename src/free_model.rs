//! The free model on this computer (plan part M, the connect-and-accounts plan): when someone
//! picks it and no model program (Ollama, LM Studio, llama.cpp) is running already, Panoram
//! checks the computer can run it, says how big the download is and asks, then downloads
//! llama.cpp's server for this platform and open-model 4B from Projord's download server through
//! fetch.rs, checks them, starts the server on this computer and connects to it.
//!
//! Panoram starts that server again each time it opens with the free model chosen, and stops it
//! when it quits. It never stops a server it didn't start.
//!
//! The same server also runs a model file the person already had (local.rs finds it): [`Weights`]
//! says which model it runs, and [`start`] starts whatever the settings chose.

use anyhow::{anyhow, bail, Context, Result};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// The model: open-model 4B (Apache 2.0), 4-bit, with its image part so it can see the screen.
const MODEL_SOURCES: [&str; 1] = ["https://builds.projord.com/models/open-model-4b"];
const MODEL_DIR: &str = "open-model-4b";
const MODEL: (&str, &str, u64) = ("open-model-4B-Q4_K_M.gguf", "217002fa8008ef4fc6d548353a3aebef055a96e6ff8e0e2c0953ef8254a89c14", 3_032_091_584);
const VISION: (&str, &str, u64) = ("mmproj-open-model-4B-Q8_0.gguf", "5a5ba634d46f9888599963bfc52194eadf099e1efdbee46d71957d911cf62654", 366_894_560);
const MODEL_LICENSE: (&str, &str) = ("LICENSE", "bbedc3fda3305820b977265f01b8619d87570a6739de3a5582c3464840f1e57a");
/// The name the server gives the model.
pub const ALIAS: &str = "open-model-4b";

/// llama.cpp's server (MIT), the same release on Projord's server and on GitHub.
const ENGINE: &str = "b13559";
pub const ENGINE_SOURCES: [&str; 2] =
    ["https://builds.projord.com/engines/llama.cpp/b13559", "https://github.com/ggml-org/llama.cpp/releases/download/b13559"]; // gate: addresses; fetch::get checks each
const ENGINE_LICENSE: (&str, &str) = ("LICENSE", "94f29bbed6a22c35b992c5c6ebf0e7c92f13b836b90f36f461c9cf2f0f1d010d");

/// This platform's llama.cpp archive: (name, SHA-256, size). `vulkan`: a graphics card can be
/// used through Vulkan (Windows has a build for the processor alone too).
fn engine_archive(vulkan: bool) -> Option<(&'static str, &'static str, u64)> {
    if cfg!(all(windows, target_arch = "x86_64")) {
        Some(if vulkan {
            ("llama-b13559-bin-win-vulkan-x64.zip", "4d21c498e36e6ae685ad5a42deffb3b1824957e4fce7b522069fa341ee137031", 31_118_973)
        } else {
            ("llama-b13559-bin-win-cpu-x64.zip", "12006875947be52fd210d0b764162e86838ad7624d6e837f9978f5da8a8c8344", 27_737_702)
        })
    } else if cfg!(all(target_os = "macos", target_arch = "aarch64")) {
        Some(("llama-b13559-bin-macos-arm64.tar.gz", "59fdff6b7407771bbeb3cfe7122fcb908193905ff8b2046467a87391c9f19d44", 17_874_912))
    } else if cfg!(all(target_os = "linux", target_arch = "x86_64")) {
        Some(("llama-b13559-bin-ubuntu-vulkan-x64.tar.gz", "54c47b58beee834979eab8ea12c7aa6a79c899b93dce2e9dc19c5991dd9c5a6f", 29_481_739))
    } else if cfg!(all(target_os = "linux", target_arch = "aarch64")) {
        Some(("llama-b13559-bin-ubuntu-vulkan-arm64.tar.gz", "d00a8a2e973d733b40f2b4e2ba34c97f7bd3474ec2e0ba822d226b2f6d6c0a16", 24_879_371))
    } else {
        None
    }
}

/// The port Panoram's server listens on, on this computer only; another is picked if it's taken.
const PORT: u16 = 41780;
/// Memory below which the model doesn't run well enough to offer (the model and its working
/// space take about 5 GB).
const MIN_MEMORY_MB: u64 = 7_500;
/// Room left on the disk after the download.
const SPARE: u64 = 1_000_000_000;

pub(crate) fn engine_dir() -> PathBuf {
    crate::config::models_dir().join("llama.cpp").join(ENGINE)
}

pub(crate) fn model_dir() -> PathBuf {
    crate::config::models_dir().join(MODEL_DIR)
}

fn model_files() -> Vec<crate::fetch::File> {
    let d = model_dir();
    [(MODEL.0, MODEL.1), (VISION.0, VISION.1), MODEL_LICENSE].iter().map(|(n, s)| crate::fetch::File::new(n, d.join(n), s)).collect()
}

/// Whether this computer can run the free model, and how well.
#[derive(Clone, Debug, PartialEq)]
pub enum Fit {
    Good,
    /// It runs, but slowly: no graphics card of its own.
    Slow,
    /// No build of the model's program for this computer (Intel Macs).
    NoEngine,
    /// Too little memory: how much it has, in GB.
    LowMemory(u64),
    /// Too little free disk space: needed and free, in GB.
    NoRoom(u64, u64),
}

/// The download still needed, in bytes (0 once everything's here).
pub fn download_size() -> u64 {
    let (_, vulkan) = crate::device::cards();
    let mut n = 0;
    if !engine_ready() && engine_bundled().is_none() {
        n += engine_archive(vulkan).map(|a| a.2).unwrap_or(0);
    }
    for (f, size) in model_files().iter().zip([MODEL.2, VISION.2, 0]) {
        if !crate::fetch::is_checked(f) {
            n += size;
        }
    }
    n
}

pub fn fit() -> Fit {
    let (own_card, vulkan) = crate::device::cards();
    if engine_archive(vulkan).is_none() {
        return Fit::NoEngine;
    }
    let memory = crate::device::memory_total_mb().unwrap_or(u64::MAX);
    if memory < MIN_MEMORY_MB {
        return Fit::LowMemory((memory + 512) / 1024);
    }
    let need = download_size();
    let free = crate::device::disk_free(&crate::config::models_dir()).unwrap_or(u64::MAX);
    if need > 0 && free < need + SPARE {
        let gb = |b: u64| (b + 500_000_000) / 1_000_000_000;
        return Fit::NoRoom(gb(need + SPARE), gb(free));
    }
    // Apple silicon shares its memory with a fast built-in card.
    let apple = cfg!(all(target_os = "macos", target_arch = "aarch64"));
    if apple || own_card {
        Fit::Good
    } else {
        Fit::Slow
    }
}

/// Size in GB, said aloud ("3.4 GB").
pub fn gb(bytes: u64) -> String {
    format!("{:.1} GB", bytes as f64 / 1e9)
}

/// What Pano says on picking the free model when nothing's running: the question, or why not.
/// The second part is true when it's a question.
pub fn offer_line(fit: &Fit, size: u64) -> (String, bool) {
    match fit {
        Fit::Good => (
            format!("I can set up a free model that runs right here, so what it works on stays on this computer. It's a {} download. Should I go ahead?", gb(size)),
            true,
        ),
        Fit::Slow => (
            format!(
                "I can set up a free model that runs right here, so what it works on stays on this computer. It's a {} download. This computer doesn't have a graphics card of its own, though, so it'll be slow, and replies could take a minute or more. Do you still want it?",
                gb(size)
            ),
            true,
        ),
        Fit::NoEngine => (
            "The free model doesn't run on Intel Macs yet, sorry. You could use a key from one of the online services instead, or sign in to Projord.".to_string(),
            false,
        ),
        Fit::LowMemory(gb) => (
            format!("This computer has {gb} GB of memory, and the free model needs at least 8, so it wouldn't run well here. You could use a key from one of the online services instead, or sign in to Projord."),
            false,
        ),
        Fit::NoRoom(need, free) => (
            format!("The free model needs about {need} GB of space, and this computer has {free} GB free. Once there's room, just ask for it again."),
            false,
        ),
    }
}

/// Whether what was said agrees to the download, turns it down, or neither.
pub fn answer(text: &str) -> Option<bool> {
    if let Some(a) = crate::screen_guard::answer(text) {
        return Some(a);
    }
    let t = format!(" {} ", text.to_lowercase().replace(|c: char| !c.is_alphanumeric() && c != '\'', " "));
    let has = |l: &[&str]| l.iter().any(|p| t.contains(&format!(" {p} ")));
    if has(&["no thanks", "not now", "never mind", "don't", "skip it", "rather not"]) {
        Some(false)
    } else if has(&["download", "go for it", "set it up", "let's do it", "please do", "i do", "i want it", "why not"]) {
        Some(true)
    } else {
        None
    }
}

/// The engine's files as the full build carries them, laid out under `models` (bundle.rs).
/// None on macOS: llama.cpp's Mac archive holds programs signed by someone else, and Apple's
/// notary refuses an app carrying them (0.5.0's build, December 22, 2026). Re-signing them would
/// change the archive and its SHA-256, so a Mac downloads it the first time it's needed, as an
/// Intel Mac always has.
pub fn bundled_engine_files(models: &Path) -> Option<(&'static str, Vec<&'static str>, Vec<crate::fetch::File>)> {
    if cfg!(target_os = "macos") {
        return None;
    }
    let (name, sha, _) = engine_archive(true)?;
    let dir = models.join("llama.cpp").join(ENGINE);
    Some((
        "the program that runs models",
        ENGINE_SOURCES.to_vec(),
        vec![crate::fetch::File::new(name, dir.join(name), sha), crate::fetch::File::new(ENGINE_LICENSE.0, dir.join("LICENSE"), ENGINE_LICENSE.1)],
    ))
}

/// Installs the engine alone, for running a model file found on the computer: unpacked from
/// the first download if it's there, otherwise downloaded (about 20 to 30 MB).
pub fn ensure_engine() -> Result<()> {
    install_engine(&AtomicBool::new(false), &|_| {})
}

/// Everything is here and checked (no download needed to start).
pub fn installed() -> bool {
    engine_ready() && model_files().iter().all(crate::fetch::is_checked)
}

/// The server program, unpacked and checked against its archive.
fn engine_ready() -> bool {
    server_path().is_some_and(|p| p.exists()) && std::fs::read_to_string(engine_dir().join(".unpacked")).is_ok_and(|s| !s.trim().is_empty())
}

fn server_name() -> &'static str {
    if cfg!(windows) {
        "llama-server.exe"
    } else {
        "llama-server"
    }
}

/// Where llama-server is once unpacked (the archives keep it at the top or in build/bin).
pub(crate) fn server_path() -> Option<PathBuf> {
    find(&engine_dir().join("bin"), server_name(), 4)
}

fn find(dir: &Path, name: &str, depth: u32) -> Option<PathBuf> {
    let entries = std::fs::read_dir(dir).ok()?;
    let mut dirs = vec![];
    for e in entries.flatten() {
        let p = e.path();
        if p.is_dir() {
            dirs.push(p);
        } else if p.file_name().is_some_and(|n| n == name) {
            return Some(p);
        }
    }
    if depth == 0 {
        return None;
    }
    dirs.iter().find_map(|d| find(d, name, depth - 1))
}

/// The engine archive this copy of Panoram carries in its first download (bundle.rs), if any.
fn engine_bundled() -> Option<(&'static str, &'static str, u64)> {
    [true, false].into_iter().filter_map(engine_archive).find(|a| crate::bundle::has(a.1))
}

/// The llama.cpp archive for this computer: the one this copy of Panoram carries, if it carries
/// one (on Windows the Vulkan build, which runs on the processor when there's no Vulkan),
/// otherwise the one that fits its graphics card.
fn engine_choice() -> Option<(&'static str, &'static str, u64)> {
    engine_bundled().or_else(|| engine_archive(crate::device::cards().1))
}

pub(crate) fn install_engine(cancel: &AtomicBool, report: &dyn Fn(&crate::fetch::Progress)) -> Result<()> {
    if engine_ready() {
        return Ok(());
    }
    let (name, sha, _) = engine_choice().ok_or_else(|| anyhow!("no llama.cpp build for this computer"))?;
    let dir = engine_dir();
    let files = [crate::fetch::File::new(name, dir.join(name), sha), crate::fetch::File::new(ENGINE_LICENSE.0, dir.join("LICENSE"), ENGINE_LICENSE.1)];
    crate::fetch::get("the free model", &ENGINE_SOURCES, &files, cancel, report)?;
    let bin = dir.join("bin");
    let _ = std::fs::remove_dir_all(&bin);
    std::fs::create_dir_all(&bin)?;
    // tar unpacks both: Windows 10 and 11 have it (and it reads .zip), as do macOS and Linux.
    let tar = if cfg!(windows) { std::env::var("SystemRoot").map(|r| format!("{r}\\System32\\tar.exe")).unwrap_or_else(|_| "tar".into()) } else { "tar".into() };
    let mut cmd = Command::new(tar);
    cmd.arg("-xf").arg(dir.join(name)).arg("-C").arg(&bin).stdout(Stdio::null()).stderr(Stdio::piped());
    no_window(&mut cmd);
    let out = cmd.output().context("unpacking llama.cpp")?;
    if !out.status.success() {
        bail!("unpacking llama.cpp failed: {}", String::from_utf8_lossy(&out.stderr).trim());
    }
    if server_path().is_none() {
        bail!("llama.cpp's archive has no {}", server_name());
    }
    std::fs::write(dir.join(".unpacked"), sha)?;
    // The archive isn't needed once unpacked.
    let _ = std::fs::remove_file(dir.join(name));
    Ok(())
}

#[cfg(windows)]
pub(crate) fn no_window(cmd: &mut Command) {
    use std::os::windows::process::CommandExt;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    cmd.creation_flags(CREATE_NO_WINDOW);
}

#[cfg(not(windows))]
pub(crate) fn no_window(_: &mut Command) {}

/// The model Panoram's server runs: its free model, or a file found on the computer.
#[derive(Clone, Debug, PartialEq)]
pub struct Weights {
    pub model: PathBuf,
    /// The image part, so it can see the screen.
    pub mmproj: Option<PathBuf>,
    /// The name the server gives the model.
    pub alias: String,
}

impl Weights {
    pub fn free() -> Weights {
        let d = model_dir();
        Weights { model: d.join(MODEL.0), mmproj: Some(d.join(VISION.0)), alias: ALIAS.to_string() }
    }

    pub fn file(model: &Path, mmproj: Option<&Path>) -> Weights {
        let alias = model.file_stem().map(|s| s.to_string_lossy().to_lowercase()).unwrap_or_else(|| "local".into());
        Weights { model: model.to_path_buf(), mmproj: mmproj.map(Path::to_path_buf), alias }
    }

    pub fn is_free(&self) -> bool {
        self.model == Weights::free().model
    }
}

/// The server Panoram started, its address, and the model it runs.
static SERVER: Mutex<Option<(Child, String, Weights)>> = Mutex::new(None);

/// The address of the server Panoram started, if it's running.
pub fn running_url() -> Option<String> {
    let mut s = SERVER.lock().ok()?;
    let (child, url, _) = s.as_mut()?;
    match child.try_wait() {
        Ok(None) => Some(url.clone()),
        _ => None,
    }
}

/// The model Panoram's server runs, while it's running.
pub fn running_weights() -> Option<Weights> {
    running_url()?;
    SERVER.lock().ok()?.as_ref().map(|(_, _, w)| w.clone())
}

/// Whether `url` is a server Panoram started: its own llama-server (the free model or a file it
/// found), or Ollama or LM Studio it started (local.rs).
pub fn is_ours(url: &str) -> bool {
    running_url().is_some_and(|u| u == url) || crate::local::started(url)
}

/// Whether the server at `url` lists its models, asked with Panoram's key for it (local_trust.rs).
fn answers(url: &str) -> bool {
    answers_with(url, crate::local_trust::key_for(url).as_deref())
}

pub(crate) fn answers_with(url: &str, key: Option<&str>) -> bool {
    let agent: ureq::Agent = ureq::Agent::config_builder().timeout_global(Some(Duration::from_millis(800))).http_status_as_error(false).build().into();
    let mut req = agent.get(&format!("{url}/models"));
    if let Some(k) = key {
        req = req.header("Authorization", &format!("Bearer {k}"));
    }
    req.call().is_ok_and(|r| r.status().is_success())
}

fn port_free(port: u16) -> bool {
    std::net::TcpListener::bind(("127.0.0.1", port)).is_ok()
}

/// Starts llama-server with the model (if Panoram's isn't running already) and waits until it
/// answers. Returns its OpenAI-compatible address.
/// Held while starting, so two starts at once (Panoram opening, Pano turning on) can't run two servers.
static START_LOCK: Mutex<()> = Mutex::new(());

/// Starts what the settings chose for Panoram to run (config.rs `local_start`): a model file it
/// found, Ollama or LM Studio, or else the free model.
pub fn start() -> Result<String> {
    match crate::config::Config::load().local_start {
        Some(crate::config::LocalStart::File { model, mmproj }) => start_weights(&Weights::file(&model, mmproj.as_deref())),
        Some(program) => crate::local::start_program(&program),
        None => start_free(),
    }
}

/// Starts the free model.
pub fn start_free() -> Result<String> {
    start_weights(&Weights::free())
}

/// Starts llama-server with `w` (if it isn't running that model already; another model is
/// stopped first) and waits until it answers.
pub fn start_weights(w: &Weights) -> Result<String> {
    let _one = START_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(url) = running_url() {
        if running_weights().as_ref() == Some(w) {
            return Ok(url);
        }
        stop_engine();
    }
    if !w.model.is_file() {
        bail!("the model file {} isn't there any more", w.model.display());
    }
    let server = server_path().ok_or_else(|| anyhow!("llama.cpp isn't installed"))?;
    // Only one Panoram runs (link.rs), and it has no server of its own yet, so any server still
    // running from Panoram's folder was left by a copy that ended: it would hold the graphics
    // card's memory and make this one slow.
    stop_leftovers();
    let port = if port_free(PORT) {
        PORT
    } else {
        std::net::TcpListener::bind("127.0.0.1:0")?.local_addr()?.port()
    };
    let url = format!("http://127.0.0.1:{port}/v1");
    let log = std::fs::File::create(engine_dir().join("server.log"))?;
    // A new key each start, so only Panoram can use it (local_trust.rs).
    let key = crate::local_trust::new_key();
    let mut cmd = Command::new(&server);
    cmd.env(crate::local_trust::KEY_ENV, &key).args(crate::local_trust::SERVER_ARGS);
    cmd.arg("-m").arg(&w.model);
    if let Some(m) = &w.mmproj {
        cmd.arg("--mmproj").arg(m);
    }
    cmd.args(["--host", "127.0.0.1", "--port", &port.to_string(), "--alias", &w.alias, "-c", "16384", "-ngl", "99", "--jinja"])
        .current_dir(server.parent().unwrap_or(Path::new(".")))
        .stdin(Stdio::null())
        .stdout(log.try_clone()?)
        .stderr(log);
    no_window(&mut cmd);
    dies_with_parent(&mut cmd);
    let child = cmd.spawn().with_context(|| format!("starting {}", server.display()))?;
    let pid = child.id();
    ends_with_panoram(&child);
    crate::local_trust::add_own(&url, &key, pid);
    crate::logs::append("free model", &format!("started llama-server (pid {pid}) on port {port} with {}", w.alias));
    if let Ok(mut s) = SERVER.lock() {
        *s = Some((child, url.clone(), w.clone()));
    }
    // Loading the model takes a few seconds, longer the first time.
    let t = Instant::now();
    while t.elapsed() < Duration::from_secs(180) {
        if answers_with(&url, Some(&key)) {
            // The program answering on the port must be the one just started.
            if let Err(e) = crate::local_trust::verify_own(&url) {
                stop_engine();
                return Err(e);
            }
            return Ok(url);
        }
        if running_url().is_none() {
            let tail = std::fs::read_to_string(engine_dir().join("server.log")).unwrap_or_default();
            let tail: Vec<&str> = tail.lines().rev().take(5).collect();
            stop_engine();
            bail!("llama-server stopped while starting: {}", tail.into_iter().rev().collect::<Vec<_>>().join(" / "));
        }
        std::thread::sleep(Duration::from_millis(500));
    }
    stop_engine();
    bail!("llama-server didn't answer within 3 minutes")
}

/// Stops the server Panoram started (on quitting). Never touches one it didn't start.
/// Set when the free model finished starting for a Pano that couldn't turn on without it.
static READY_FOR_PANO: AtomicBool = AtomicBool::new(false);
/// Set while [`start_for_pano`] is waiting, so a second "turn on" doesn't start another.
static STARTING_FOR_PANO: AtomicBool = AtomicBool::new(false);

/// Starts the free model (or waits for one still loading) in the background, for turning Pano on
/// once it answers: [`take_ready_for_pano`] says when. `failed` hears why, if it can't.
pub fn start_for_pano(failed: impl FnOnce(String) + Send + 'static) {
    if STARTING_FOR_PANO.swap(true, Ordering::SeqCst) {
        return;
    }
    std::thread::spawn(move || {
        let result = start().and_then(|url| {
            // Already running but still loading: wait until it answers.
            let t = Instant::now();
            while t.elapsed() < Duration::from_secs(180) {
                if answers(&url) {
                    return Ok(url);
                }
                if running_url().is_none() && !crate::local::started(&url) {
                    bail!("llama-server stopped while loading the model");
                }
                std::thread::sleep(Duration::from_millis(500));
            }
            bail!("llama-server didn't answer within 3 minutes")
        });
        STARTING_FOR_PANO.store(false, Ordering::SeqCst);
        match result {
            Ok(_) => {
                READY_FOR_PANO.store(true, Ordering::SeqCst);
                crate::link::wake();
            }
            Err(e) => {
                crate::logs::append("free model", &format!("couldn't start for Pano: {e:#}"));
                failed(format!("{e:#}"));
            }
        }
    });
}

/// Whether the free model just became ready for a Pano waiting on it (once).
pub fn take_ready_for_pano() -> bool {
    READY_FOR_PANO.swap(false, Ordering::SeqCst)
}

/// Stops what Panoram started for the model on this computer (on quitting): its llama-server,
/// and Ollama or LM Studio's server if Panoram started them (local.rs). Never touches a server
/// it didn't start.
pub fn stop() {
    stop_engine();
    crate::local::stop_started();
}

/// Ties the server to Panoram: on Windows it joins a job that closes it when Panoram ends, even
/// if Panoram crashes or is ended from Task Manager, so no copy is left holding the graphics
/// card's memory. Elsewhere [`stop`] on quitting does it.
#[cfg(windows)]
fn ends_with_panoram(child: &std::process::Child) {
    use std::os::windows::io::AsRawHandle;
    use std::sync::OnceLock;
    use windows_sys::Win32::System::JobObjects::{
        AssignProcessToJobObject, CreateJobObjectW, JobObjectExtendedLimitInformation, SetInformationJobObject,
        JOBOBJECT_EXTENDED_LIMIT_INFORMATION, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
    };
    // One job for Panoram's life. Its handle is never closed, so Windows closes it, and the
    // servers in it, when Panoram's process ends.
    static JOB: OnceLock<usize> = OnceLock::new();
    let job = *JOB.get_or_init(|| unsafe {
        let job = CreateJobObjectW(std::ptr::null(), std::ptr::null());
        if job.is_null() {
            return 0;
        }
        let mut info: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = std::mem::zeroed();
        info.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
        let ok = SetInformationJobObject(
            job,
            JobObjectExtendedLimitInformation,
            &info as *const _ as *const std::ffi::c_void,
            std::mem::size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32,
        );
        if ok == 0 {
            return 0;
        }
        job as usize
    });
    if job == 0 || unsafe { AssignProcessToJobObject(job as _, child.as_raw_handle() as _) } == 0 {
        crate::logs::append("free model", "couldn't tie llama-server to Panoram: it stops on quitting only");
    }
}

#[cfg(not(windows))]
fn ends_with_panoram(_child: &std::process::Child) {}

/// On Linux the server is told to end when Panoram does (PR_SET_PDEATHSIG). macOS has no such
/// signal: [`stop_leftovers`] catches what a crash leaves there.
#[cfg(target_os = "linux")]
fn dies_with_parent(cmd: &mut Command) {
    use std::os::unix::process::CommandExt;
    unsafe {
        cmd.pre_exec(|| {
            libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGTERM);
            Ok(())
        });
    }
}

#[cfg(not(target_os = "linux"))]
fn dies_with_parent(_cmd: &mut Command) {}

/// Whether `exe` is a llama-server inside Panoram's own models folder (never anyone else's).
fn is_panorams_server(exe: &Path) -> bool {
    let name = exe.file_name().and_then(|n| n.to_str()).unwrap_or("");
    if !name.eq_ignore_ascii_case(server_name()) {
        return false;
    }
    let ours = crate::config::models_dir().join("llama.cpp");
    let (a, b) = (exe.to_string_lossy().to_lowercase(), ours.to_string_lossy().to_lowercase());
    #[cfg(windows)]
    let (a, b) = (a.replace('/', "\\"), b.replace('/', "\\"));
    a.starts_with(&b)
}

/// Ends llama-servers from Panoram's folder that aren't this copy's own: left by a copy that
/// crashed or was ended before it could stop them. Logs how many.
fn stop_leftovers() {
    let mine = SERVER.lock().ok().and_then(|s| s.as_ref().map(|(c, _, _)| c.id()));
    let mut stopped = 0;
    for (pid, exe) in processes() {
        if Some(pid) == mine || pid == std::process::id() || !is_panorams_server(&exe) {
            continue;
        }
        if kill(pid) {
            stopped += 1;
        }
    }
    if stopped > 0 {
        crate::logs::append("free model", &format!("stopped {stopped} llama-server left running by an earlier Panoram"));
    }
}

#[cfg(windows)]
fn processes() -> Vec<(u32, PathBuf)> {
    use windows_sys::Win32::Foundation::CloseHandle;
    use windows_sys::Win32::System::Diagnostics::ToolHelp::{
        CreateToolhelp32Snapshot, Process32FirstW, Process32NextW, PROCESSENTRY32W, TH32CS_SNAPPROCESS,
    };
    use windows_sys::Win32::System::Threading::{OpenProcess, QueryFullProcessImageNameW, PROCESS_QUERY_LIMITED_INFORMATION};
    let mut out = vec![];
    unsafe {
        let snap = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0);
        if snap.is_null() || snap as isize == -1 {
            return out;
        }
        let mut e: PROCESSENTRY32W = std::mem::zeroed();
        e.dwSize = std::mem::size_of::<PROCESSENTRY32W>() as u32;
        let mut more = Process32FirstW(snap, &mut e) != 0;
        while more {
            let len = e.szExeFile.iter().position(|&c| c == 0).unwrap_or(e.szExeFile.len());
            let name = String::from_utf16_lossy(&e.szExeFile[..len]);
            if name.eq_ignore_ascii_case(server_name()) {
                let h = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, e.th32ProcessID);
                if !h.is_null() {
                    let mut buf = [0u16; 1024];
                    let mut n = buf.len() as u32;
                    if QueryFullProcessImageNameW(h, 0, buf.as_mut_ptr(), &mut n) != 0 {
                        out.push((e.th32ProcessID, PathBuf::from(String::from_utf16_lossy(&buf[..n as usize]))));
                    }
                    CloseHandle(h);
                }
            }
            more = Process32NextW(snap, &mut e) != 0;
        }
        CloseHandle(snap);
    }
    out
}

#[cfg(not(windows))]
fn processes() -> Vec<(u32, PathBuf)> {
    // `comm` is the full path on macOS; on Linux /proc/<pid>/exe gives it.
    let Ok(out) = Command::new("ps").args(["-axo", "pid=,comm="]).output() else {
        return vec![];
    };
    String::from_utf8_lossy(&out.stdout)
        .lines()
        .filter_map(|l| {
            let l = l.trim_start();
            let (pid, comm) = l.split_once(char::is_whitespace)?;
            let pid: u32 = pid.parse().ok()?;
            let exe = std::fs::read_link(format!("/proc/{pid}/exe")).unwrap_or_else(|_| PathBuf::from(comm.trim()));
            Some((pid, exe))
        })
        .collect()
}

#[cfg(windows)]
fn kill(pid: u32) -> bool {
    use windows_sys::Win32::Foundation::CloseHandle;
    use windows_sys::Win32::System::Threading::{OpenProcess, TerminateProcess, PROCESS_TERMINATE};
    unsafe {
        let h = OpenProcess(PROCESS_TERMINATE, 0, pid);
        if h.is_null() {
            return false;
        }
        let ok = TerminateProcess(h, 1) != 0;
        CloseHandle(h);
        ok
    }
}

#[cfg(not(windows))]
fn kill(pid: u32) -> bool {
    unsafe { libc::kill(pid as i32, libc::SIGTERM) == 0 }
}

/// Stops Panoram's own llama-server, if it's running.
pub fn stop_engine() {
    if let Some((mut child, url, _)) = SERVER.lock().ok().and_then(|mut s| s.take()) {
        let _ = child.kill();
        let _ = child.wait();
        crate::local_trust::remove_own(&url);
        crate::logs::append("free model", "stopped llama-server");
    }
}

/// Setting the free model up in the background: downloading, checking, starting. Dropping it
/// stops the download (finished parts are kept for next time).
pub struct Setup {
    cancel: Arc<AtomicBool>,
    result: Arc<Mutex<Option<Result<String, String>>>>,
}

impl Setup {
    /// `report` hears each 1% of the download.
    pub fn begin(report: impl Fn(&crate::fetch::Progress) + Send + 'static) -> Setup {
        let cancel = Arc::new(AtomicBool::new(false));
        let result = Arc::new(Mutex::new(None));
        let (c, r) = (cancel.clone(), result.clone());
        let _ = std::thread::Builder::new().name("free model".into()).spawn(move || {
            let run = || -> Result<String> {
                // One count for the program and the model together, so the bar's line goes from
                // 0 to 100 once.
                let total = download_size();
                let (_, vulkan) = crate::device::cards();
                let engine = if engine_ready() || engine_bundled().is_some() { 0 } else { engine_archive(vulkan).map(|a| a.2).unwrap_or(0) };
                let whole = |before: u64| {
                    let report = &report;
                    move |p: &crate::fetch::Progress| {
                        report(&crate::fetch::Progress { what: p.what.clone(), done: (before + p.done).min(total), total })
                    }
                };
                install_engine(&c, &whole(0))?;
                crate::fetch::get("the free model", &MODEL_SOURCES, &model_files(), &c, &whole(engine))?; // gate: fetch::get checks each source
                if c.load(Ordering::Relaxed) {
                    return Err(crate::fetch::Cancelled.into());
                }
                start_free()
            };
            let out = run().map_err(|e| {
                crate::logs::append("free model", &format!("{e:#}"));
                if crate::fetch::is_cancelled(&e) {
                    "stopped".to_string()
                } else {
                    format!("{e:#}")
                }
            });
            if let Ok(mut r) = r.lock() {
                *r = Some(out);
            }
        });
        Setup { cancel, result }
    }

    /// The address once it's running, or why it failed; None while it's still going.
    pub fn result(&self) -> Option<Result<String, String>> {
        self.result.lock().ok().and_then(|mut r| r.take())
    }

    pub fn stop(&self) {
        self.cancel.store(true, Ordering::Relaxed);
    }
}

impl Drop for Setup {
    fn drop(&mut self) {
        self.stop();
    }
}

/// Said when the download starts.
pub const STARTED: &str = "Okay, I'm downloading it now. I'll let you know when it's ready.";
/// Said when it's already downloaded and just needs starting.
pub const STARTING: &str = "The free model is already on this computer, so I'm starting it up.";
/// Turned down.
pub const DECLINED: &str = "Okay, I won't download it.";
/// Stopped while downloading.
pub const STOPPED: &str = "Okay, I've stopped the download. What's done so far is kept, so it picks up from there next time.";

/// Said to anything else while it downloads.
pub fn busy_line() -> String {
    match crate::fetch::now().and_then(|p| p.percent()) {
        Some(n) => format!("I'm still setting up the free model, it's {n}% downloaded. I'll let you know when it's ready."),
        None => "I'm still setting up the free model. I'll let you know when it's ready.".to_string(),
    }
}

/// Said when it couldn't be set up.
pub fn failed_line(why: &str) -> String {
    if why.contains("llama-server") {
        "The free model downloaded, but it wouldn't start on this computer. You could use a key from one of the online services instead.".to_string()
    } else {
        "I couldn't download the free model. It might be the internet connection. Want me to try again?".to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hears_yes_and_no_in_any_words() {
        for yes in ["yes", "yeah go ahead", "sure, download it", "okay", "go for it", "yes please"] {
            assert_eq!(answer(yes), Some(true), "{yes}");
        }
        for no in ["no", "no thanks", "not now", "never mind", "I'd rather not"] {
            assert_eq!(answer(no), Some(false), "{no}");
        }
        assert_eq!(answer("what's the weather"), None);
    }

    #[test]
    fn lines_ask_without_scripting_the_answer() {
        for fit in [Fit::Good, Fit::Slow, Fit::NoEngine, Fit::LowMemory(4), Fit::NoRoom(5, 2)] {
            let (line, question) = offer_line(&fit, 3_400_000_000);
            // No "say “...”": any words work (WRITING.md, "Don't script what people say").
            assert!(!line.contains('\u{201c}') && !line.contains('"'), "{line}");
            assert_eq!(question, line.ends_with('?'), "{line}");
        }
        assert!(offer_line(&Fit::Good, 3_431_000_000).0.contains("3.4 GB"));
    }

    /// The whole setup on this computer: downloads llama.cpp and the model into Panoram's models
    /// folder (about 3.4 GB the first time), starts the server, asks it something, and stops it.
    /// `cargo test --profile quick -- --ignored free_model_end_to_end --nocapture`.
    #[test]
    #[ignore]
    fn free_model_end_to_end() {
        println!("fit: {:?}, still to download: {}", fit(), gb(download_size()));
        let setup = Setup::begin(|p| {
            if let Some(n) = p.percent().filter(|n| n % 10 == 0) {
                println!("{} {n}%", p.what);
            }
        });
        let url = loop {
            if let Some(r) = setup.result() {
                break r.unwrap();
            }
            std::thread::sleep(Duration::from_millis(500));
        };
        assert!(installed() && is_ours(&url));
        let mut r = ureq::post(&format!("{url}/chat/completions"))
            .send_json(serde_json::json!({ "model": ALIAS, "max_tokens": 20,
                "messages": [{ "role": "user", "content": "Say hello in three words." }] }))
            .unwrap();
        let v: serde_json::Value = r.body_mut().read_json().unwrap();
        println!("{url} answered: {}", v["choices"][0]["message"]["content"]);
        stop();
        assert!(running_url().is_none() && !answers(&url));
    }

    #[test]
    fn this_platform_has_an_engine() {
        let intel_mac = cfg!(all(target_os = "macos", target_arch = "x86_64"));
        assert_eq!(engine_archive(true).is_some(), !intel_mac);
    }

    #[test]
    fn leftovers_are_only_panorams_own_servers() {
        let ours = crate::config::models_dir().join("llama.cpp").join("b1").join("bin").join(server_name());
        assert!(is_panorams_server(&ours));
        // Someone else's llama-server, or another program in Panoram's folder, is never stopped.
        assert!(!is_panorams_server(&std::env::temp_dir().join("llama.cpp").join(server_name())));
        assert!(!is_panorams_server(&crate::config::models_dir().join("llama.cpp").join("llama-cli.exe")));
    }
}

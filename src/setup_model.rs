//! Pano's setup model (owner, Dec 21, 2026): a small part of Projord AI that ships with Panoram and
//! runs on this computer, so setup is understood offline and before the terms, with nothing sent
//! anywhere. It only understands setup (setup_ai.rs): which way to connect an AI, the names,
//! Pano's own controls and questions about the choices. Its job is to get the person onto an AI
//! other than itself, so it isn't a general assistant.
//!
//! It runs the way the free model does (free_model.rs): llama.cpp's server on this computer,
//! asked in the OpenAI format through llm.rs as `Provider::Local`. On the processor only, with a
//! few threads, so it starts fast and leaves the graphics card alone. It starts when setup does
//! ([`Session`]) and stops when setup ends or Panoram quits.
//!
//! It's never trained on what people say: Projord trains it on examples it writes and records
//! itself, and each version is reviewed before it ships (docs/setup-model-plan.md). Until a
//! version is approved, [`RELEASE`] is None and setup uses its set phrases and the sorter
//! (understand.rs), as it does whenever this model can't load. `PANORAM_SETUP_MODEL` (a .gguf
//! path) runs a candidate for evaluation.

use crate::config::{Provider, RunSettings};
use anyhow::{anyhow, bail, Context, Result};
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::sync::atomic::AtomicBool;
use std::sync::Mutex;
use std::time::{Duration, Instant};

/// An approved version: its file and SHA-256.
pub struct Release {
    pub file: &'static str,
    pub sha256: &'static str,
}

/// The approved version that ships, carried in the full build and downloaded with updates when it
/// changes. None until the first one is approved (docs/setup-model-plan.md).
pub const RELEASE: Option<Release> = None;
pub const SOURCES: [&str; 1] = ["https://builds.projord.com/models/projord-setup"];
const DIR: &str = "projord-setup";
/// The name the server gives the model.
pub const ALIAS: &str = "projord-setup";
const PORT: u16 = 41781;
/// Room for the instructions, the step and the conversation so far.
const CONTEXT: u32 = 4096;

fn release_file(models: &std::path::Path) -> Option<crate::fetch::File> {
    let r = RELEASE?;
    Some(crate::fetch::File::new(r.file, models.join(DIR).join(r.file), r.sha256))
}

/// What the full build carries for it (bundle.rs), once a version is approved.
pub fn files_for_bundle(models: &std::path::Path) -> Option<Vec<crate::fetch::File>> {
    release_file(models).map(|f| vec![f])
}

/// The model file: a candidate named by `PANORAM_SETUP_MODEL`, or the approved version, copied out
/// of this copy of Panoram (or downloaded with an update) and checked.
fn model_path() -> Result<PathBuf> {
    if let Some(p) = std::env::var_os("PANORAM_SETUP_MODEL").map(PathBuf::from) {
        return if p.is_file() { Ok(p) } else { Err(anyhow!("{} isn't a file", p.display())) };
    }
    let f = release_file(&crate::config::models_dir()).ok_or_else(|| anyhow!("no setup model approved yet"))?;
    crate::fetch::get("Pano's setup model", &SOURCES, std::slice::from_ref(&f), &AtomicBool::new(false), &|_| {})?; // gate: fetch::get checks each source
    Ok(f.to)
}

/// Whether this copy has a setup model to run (and it isn't turned off with
/// `PANORAM_SETUP_AI=0`).
pub fn exists() -> bool {
    !std::env::var("PANORAM_SETUP_AI").is_ok_and(|v| v == "0") && (std::env::var_os("PANORAM_SETUP_MODEL").is_some() || RELEASE.is_some())
}

enum State {
    Off,
    Loading,
    Ready(Child, String),
    Failed,
}

static STATE: Mutex<State> = Mutex::new(State::Off);

/// The settings to ask it with, once it's running.
pub fn settings() -> Option<RunSettings> {
    let mut s = STATE.lock().ok()?;
    let url = match &mut *s {
        State::Ready(child, url) => match child.try_wait() {
            Ok(None) => url.clone(),
            _ => {
                crate::logs::append("setup model", "the server stopped");
                *s = State::Failed;
                return None;
            }
        },
        _ => return None,
    };
    Some(RunSettings {
        provider: Provider::Local,
        api_key: String::new(),
        base_url: url,
        agent_model: ALIAS.into(),
        fast_model: None,
        router_model: ALIAS.into(),
        projord: false,
        simple_local: None,
    })
}

/// Whether `url` is the setup model's server, the one Panoram started on this computer.
pub fn is_ours(url: &str) -> bool {
    STATE.lock().is_ok_and(|s| matches!(&*s, State::Ready(_, u) if u == url && u.starts_with("http://127.0.0.1:")))
}

/// Whether it's still starting.
pub fn loading() -> bool {
    STATE.lock().is_ok_and(|s| matches!(*s, State::Loading))
}

/// Starts it in the background (once), then asks it something short so the instructions are
/// read before the first thing said (`warm`, from setup_ai.rs).
pub fn start(warm: fn()) {
    if !exists() {
        return;
    }
    {
        let Ok(mut s) = STATE.lock() else { return };
        if !matches!(*s, State::Off | State::Failed) {
            return;
        }
        *s = State::Loading;
    }
    let _ = std::thread::Builder::new().name("setup model".into()).spawn(move || {
        let t = Instant::now();
        match launch() {
            Ok((child, url)) => {
                if let Ok(mut s) = STATE.lock() {
                    *s = State::Ready(child, url);
                }
                warm();
                crate::logs::append("setup model", &format!("ready in {:.1} s", t.elapsed().as_secs_f32()));
            }
            Err(e) => {
                crate::logs::append("setup model", &format!("couldn't start ({e:#}); set phrases instead"));
                if let Ok(mut s) = STATE.lock() {
                    *s = State::Failed;
                }
            }
        }
    });
}

fn launch() -> Result<(Child, String)> {
    let model = model_path()?;
    crate::free_model::install_engine(&AtomicBool::new(false), &|_| {})?;
    let server = crate::free_model::server_path().ok_or_else(|| anyhow!("llama.cpp isn't installed"))?;
    let port = if std::net::TcpListener::bind(("127.0.0.1", PORT)).is_ok() {
        PORT
    } else {
        std::net::TcpListener::bind("127.0.0.1:0")?.local_addr()?.port()
    };
    let url = format!("http://127.0.0.1:{port}/v1");
    let threads = std::thread::available_parallelism().map(|n| n.get()).unwrap_or(4).clamp(1, 4);
    std::fs::create_dir_all(crate::free_model::engine_dir())?;
    let log = std::fs::File::create(crate::free_model::engine_dir().join("setup-server.log"))?;
    // A new key each start, so only Panoram can use it (local_trust.rs).
    let key = crate::local_trust::new_key();
    let mut cmd = Command::new(&server);
    cmd.env(crate::local_trust::KEY_ENV, &key).args(crate::local_trust::SERVER_ARGS);
    cmd.arg("-m")
        .arg(&model)
        .args(["--host", "127.0.0.1", "--port", &port.to_string(), "--alias", ALIAS, "-c", &CONTEXT.to_string()])
        .args(["-ngl", "0", "-t", &threads.to_string(), "-np", "1", "--jinja"])
        .current_dir(server.parent().unwrap_or(std::path::Path::new(".")))
        .stdin(Stdio::null())
        .stdout(log.try_clone()?)
        .stderr(log);
    crate::free_model::no_window(&mut cmd);
    let mut child = cmd.spawn().with_context(|| format!("starting {}", server.display()))?;
    crate::local_trust::add_own(&url, &key, child.id());
    let t = Instant::now();
    while t.elapsed() < Duration::from_secs(60) {
        if crate::free_model::answers_with(&url, Some(&key)) {
            // The program answering on the port must be the one just started.
            if let Err(e) = crate::local_trust::verify_own(&url) {
                let _ = child.kill();
                let _ = child.wait();
                return Err(e);
            }
            return Ok((child, url));
        }
        if !matches!(child.try_wait(), Ok(None)) {
            crate::local_trust::remove_own(&url);
            bail!("llama-server stopped while loading the setup model");
        }
        std::thread::sleep(Duration::from_millis(200));
    }
    let _ = child.kill();
    let _ = child.wait();
    crate::local_trust::remove_own(&url);
    bail!("the setup model didn't load within a minute")
}

/// Stops it (setup is over, or Panoram is quitting).
pub fn stop() {
    let Ok(mut s) = STATE.lock() else { return };
    if let State::Ready(child, url) = &mut *s {
        let _ = child.kill();
        let _ = child.wait();
        crate::local_trust::remove_own(url);
        crate::logs::append("setup model", "stopped");
    }
    *s = State::Off;
}

/// Held while setup runs: starts the setup model, and stops it when setup ends.
pub struct Session;

impl Session {
    pub fn begin() -> Session {
        start(crate::setup_ai::warm);
        Session
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        stop();
    }
}

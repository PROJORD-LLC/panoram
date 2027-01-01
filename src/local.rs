//! A model on this computer, as the person's own AI (own_ai.rs), found with no screen control:
//! servers answering now in the OpenAI format (Ollama, LM Studio, llama.cpp's server), Ollama and
//! LM Studio installed but not running (their models read from their own folders, and the program
//! started hidden once the person pairs one), best first. Panoram ships no program that runs
//! models, so a model file is offered only where an installed program runs it in place: LM
//! Studio's own models folder.
//!
//! Pano asks about each, best first, whether it's the one to pair (engine/setup.rs `pair_local`).
//! That spoken yes is the yes a server on this computer needs (local_trust.rs). The one paired is
//! kept in config.json (`local_ai`); a program Panoram started for it is started again when Pano
//! starts listening, and stopped when Panoram quits. Nothing found is sent anywhere. Nothing is
//! looked for before "I agree".

use serde::{Deserialize, Serialize};
use std::io::BufRead;
use std::path::{Path, PathBuf};
use std::process::{Child, Stdio};
use std::sync::Mutex;
use std::time::{Duration, SystemTime};

/// The usual addresses: (name, OpenAI-compatible address).
const KNOWN: &[(&str, &str)] = &[("Ollama", OLLAMA_URL), ("LM Studio", LM_STUDIO_URL), ("llama.cpp", "http://localhost:8080/v1")];
const OLLAMA_URL: &str = "http://localhost:11434/v1";
const LM_STUDIO_URL: &str = "http://localhost:1234/v1";
/// How long a model program may take to start answering.
const PROGRAM_START: Duration = Duration::from_secs(30);
/// Smaller .gguf files aren't models worth offering (test files, vocabularies).
const MIN_MODEL: u64 = 50_000_000;

/// The model on this computer that was paired, as config.json keeps it.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Paired {
    /// Its OpenAI-compatible address (`.../v1`).
    pub url: String,
    /// The model asked for ("" for whatever the server has loaded).
    #[serde(default)]
    pub model: String,
    /// As Pano says it.
    pub name: String,
    /// What Panoram starts for it when it isn't running; None for a server someone else runs.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub start: Option<Start>,
    /// Whether it sees images, so the screen, when known.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sees: Option<bool>,
}

/// A program Panoram starts for the paired model.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Start {
    /// `ollama serve`.
    Ollama { program: PathBuf },
    /// `lms server start`.
    LmStudio { lms: PathBuf },
}

/// How a found model is reached.
#[derive(Clone, Debug, PartialEq)]
pub enum Reach {
    /// A server answering now.
    Running { url: String, program: &'static str },
    /// Ollama, installed but not running.
    Ollama { program: PathBuf },
    /// LM Studio, installed but its server isn't on.
    LmStudio { lms: PathBuf },
}

/// A model found on this computer.
#[derive(Clone, Debug, PartialEq)]
pub struct Candidate {
    pub reach: Reach,
    /// As Pano says it ("gemma3 4b", "Llama 3.2 3B Instruct").
    pub name: String,
    /// The model to ask the server for.
    pub model: Option<String>,
    /// Whether it sees images: None when it can't be told until it runs.
    pub sees: Option<bool>,
    /// A program with no models yet.
    pub empty: bool,
    modified: Option<SystemTime>,
}

impl Candidate {
    fn new(reach: Reach, name: String) -> Candidate {
        Candidate { reach, name, model: None, sees: None, empty: false, modified: None }
    }

    /// The program it runs in, as Pano says it.
    pub fn program(&self) -> &'static str {
        match &self.reach {
            Reach::Running { program, .. } => program,
            Reach::Ollama { .. } => "Ollama",
            Reach::LmStudio { .. } => "LM Studio",
        }
    }
}

/// Models on this computer, best first: a server running now before a program to start, models
/// that see the screen first, then the newest; programs with no models last. Nothing before "I
/// agree". Takes at most a second or two (each address is asked once, all at once).
pub fn discover() -> Vec<Candidate> {
    discover_if(crate::agreement::accepted())
}

fn discover_if(agreed: bool) -> Vec<Candidate> {
    if !agreed {
        crate::logs::append("local", "not looking for models: the terms aren't agreed yet");
        return vec![];
    }
    let mut list = running();
    let is_running = |list: &[Candidate], p: &str| list.iter().any(|c| matches!(&c.reach, Reach::Running { program, .. } if *program == p));
    if !is_running(&list, "Ollama") {
        if let Some(p) = ollama_program() {
            list.extend(ollama_models(&p));
        }
    }
    if !is_running(&list, "LM Studio") {
        if let Some(lms) = lms_program() {
            list.extend(lm_studio_models(&lms));
        }
    }
    rank(&mut list);
    crate::logs::append("local", &format!("found {} model(s) on this computer", list.iter().filter(|c| !c.empty).count()));
    list
}

/// Sorts best first.
fn rank(list: &mut [Candidate]) {
    let tier = |r: &Reach| match r {
        Reach::Running { .. } => 0,
        _ => 1,
    };
    list.sort_by(|a, b| {
        a.empty
            .cmp(&b.empty)
            .then(tier(&a.reach).cmp(&tier(&b.reach)))
            .then((b.sees == Some(true)).cmp(&(a.sees == Some(true))))
            .then(b.modified.cmp(&a.modified))
    });
}

// --- Servers running now ----------------------------------------------------------------------------

fn get_json(url: &str) -> Option<serde_json::Value> {
    let mut r = crate::llm::timed(crate::llm::agent().get(url), Duration::from_millis(800)).call().ok()?;
    if !r.status().is_success() {
        return None;
    }
    r.body_mut().read_json().ok()
}

/// Whether a server answers at `url` (`.../v1`).
pub fn answers(url: &str) -> bool {
    crate::llm::timed(crate::llm::agent().get(&format!("{}/models", url.trim_end_matches('/'))), Duration::from_millis(800))
        .call()
        .is_ok_and(|r| r.status().is_success())
}

/// The known servers that answer now, one candidate per model, asked at once.
fn running() -> Vec<Candidate> {
    let asks: Vec<_> = KNOWN.iter().map(|&(name, url)| std::thread::spawn(move || server_models(name, url))).collect();
    asks.into_iter().filter_map(|t| t.join().ok().flatten()).flatten().collect()
}

/// What a running server offers, or None if it isn't running.
fn server_models(name: &'static str, url: &'static str) -> Option<Vec<Candidate>> {
    let list = get_json(&format!("{url}/models"))?;
    let base = url.trim_end_matches("/v1");
    let ids: Vec<String> = list["data"].as_array().map(|a| a.iter().filter_map(|m| m["id"].as_str().map(String::from)).collect()).unwrap_or_default();
    let one = |id: &str| {
        let mut c = Candidate::new(Reach::Running { url: url.to_string(), program: name }, pretty_model_name(id));
        c.model = Some(id.to_string());
        c
    };
    let mut out: Vec<Candidate> = match name {
        "Ollama" => ids
            .iter()
            .filter_map(|id| {
                let caps = ollama_capabilities(base, id);
                // Embedding models can't hold a conversation.
                if caps.as_ref().is_some_and(|c| !c.iter().any(|x| x == "completion")) {
                    return None;
                }
                let mut c = one(id);
                c.sees = caps.map(|c| c.iter().any(|x| x == "vision"));
                Some(c)
            })
            .collect(),
        "LM Studio" => {
            let v0 = get_json(&format!("{base}/api/v0/models")).unwrap_or_default();
            let kind = |id: &str| v0["data"].as_array()?.iter().find(|m| m["id"] == id)?["type"].as_str().map(String::from);
            ids.iter()
                .filter_map(|id| {
                    let k = kind(id);
                    if k.as_deref() == Some("embeddings") {
                        return None;
                    }
                    let mut c = one(id);
                    c.sees = k.map(|k| k == "vlm");
                    Some(c)
                })
                .collect()
        }
        _ => {
            let sees = get_json(&format!("{base}/props")).and_then(|p| p["modalities"]["vision"].as_bool());
            ids.iter()
                .map(|id| {
                    let mut c = one(id);
                    c.sees = sees;
                    c
                })
                .collect()
        }
    };
    out.retain(|c| !c.model.as_deref().unwrap_or("").contains("embed"));
    if out.is_empty() {
        let mut c = Candidate::new(Reach::Running { url: url.to_string(), program: name }, name.to_string());
        c.empty = true;
        out.push(c);
    }
    Some(out)
}

/// What Ollama says a model can do ("completion", "vision", "tools", "embedding").
fn ollama_capabilities(base: &str, model: &str) -> Option<Vec<String>> {
    let mut r = crate::llm::timed(crate::llm::agent().post(&format!("{base}/api/show")), Duration::from_millis(1500)).send_json(serde_json::json!({ "model": model })).ok()?;
    let v: serde_json::Value = r.body_mut().read_json().ok()?;
    Some(v["capabilities"].as_array()?.iter().filter_map(|c| c.as_str().map(String::from)).collect())
}

/// "llama3.2:latest" is "llama3.2"; "gemma3:4b" is "gemma3 4b".
fn pretty_model_name(id: &str) -> String {
    let id = id.rsplit('/').next().unwrap_or(id);
    id.trim_end_matches(":latest").replace(':', " ")
}

// --- Programs installed -----------------------------------------------------------------------------

fn exe(name: &str) -> String {
    if cfg!(windows) {
        format!("{name}.exe")
    } else {
        name.to_string()
    }
}

/// A program on the PATH.
fn on_path(name: &str) -> Option<PathBuf> {
    let file = exe(name);
    std::env::split_paths(&std::env::var_os("PATH")?).map(|d| d.join(&file)).find(|p| p.is_file())
}

fn home() -> PathBuf {
    crate::user_dirs::home_dir().unwrap_or_else(|| PathBuf::from("."))
}

/// Ollama's program, where its installers put it, or on the PATH.
pub fn ollama_program() -> Option<PathBuf> {
    let mut places = vec![];
    if cfg!(windows) {
        if let Some(d) = crate::user_dirs::data_local_dir() {
            places.push(d.join("Programs/Ollama/ollama.exe"));
        }
        places.push(PathBuf::from("C:/Program Files/Ollama/ollama.exe"));
    } else if cfg!(target_os = "macos") {
        places.push(PathBuf::from("/Applications/Ollama.app/Contents/Resources/ollama"));
        places.push(home().join("Applications/Ollama.app/Contents/Resources/ollama"));
        places.push(PathBuf::from("/opt/homebrew/bin/ollama"));
        places.push(PathBuf::from("/usr/local/bin/ollama"));
    } else {
        places.push(PathBuf::from("/usr/local/bin/ollama"));
        places.push(PathBuf::from("/usr/bin/ollama"));
        places.push(home().join(".local/bin/ollama"));
    }
    places.into_iter().find(|p| p.is_file()).or_else(|| on_path("ollama"))
}

/// LM Studio's command-line tool (`lms`), which it installs in the home folder.
pub fn lms_program() -> Option<PathBuf> {
    let mut places = vec![home().join(".lmstudio/bin").join(exe("lms")), home().join(".cache/lm-studio/bin").join(exe("lms"))];
    if cfg!(target_os = "macos") {
        places.push(PathBuf::from("/Applications/LM Studio.app/Contents/Resources/app/.webpack/lms"));
    }
    places.into_iter().find(|p| p.is_file()).or_else(|| on_path("lms"))
}

/// Where Ollama keeps its models.
fn ollama_dirs() -> Vec<PathBuf> {
    if let Some(d) = std::env::var_os("OLLAMA_MODELS") {
        return vec![PathBuf::from(d)];
    }
    let mut d = vec![home().join(".ollama/models")];
    if cfg!(target_os = "linux") {
        // Installed as a service, it runs as its own user.
        d.push(PathBuf::from("/usr/share/ollama/.ollama/models"));
    }
    d
}

/// Ollama's models, read from its folder (it isn't running): one candidate each, or one saying it
/// has none.
fn ollama_models(program: &Path) -> Vec<Candidate> {
    let mut out = vec![];
    for dir in ollama_dirs() {
        // manifests/<registry>/<namespace>/<model>/<tag>
        for (parts, path) in files_under(&dir.join("manifests"), 4) {
            let [registry, namespace, model, tag] = parts.as_slice() else { continue };
            let name = ollama_name(registry, namespace, model, tag);
            let Ok(text) = std::fs::read_to_string(&path) else { continue };
            let Ok(m) = serde_json::from_str::<serde_json::Value>(&text) else { continue };
            let layers = m["layers"].as_array().cloned().unwrap_or_default();
            let kind = |l: &serde_json::Value| l["mediaType"].as_str().unwrap_or("").to_string();
            if !layers.iter().any(|l| kind(l) == "application/vnd.ollama.image.model") || name.contains("embed") {
                continue;
            }
            let mut c = Candidate::new(Reach::Ollama { program: program.to_path_buf() }, pretty_model_name(&name));
            let projector = layers.iter().any(|l| kind(l) == "application/vnd.ollama.image.projector");
            c.sees = (projector || looks_like_vision(&name)).then_some(true);
            c.modified = std::fs::metadata(&path).and_then(|m| m.modified()).ok();
            c.model = Some(name);
            out.push(c);
        }
    }
    if out.is_empty() {
        let mut c = Candidate::new(Reach::Ollama { program: program.to_path_buf() }, "Ollama".into());
        c.empty = true;
        out.push(c);
    }
    out
}

/// Ollama's name for a model: "llama3.2:latest", or "namespace/model:tag" outside its library.
fn ollama_name(registry: &str, namespace: &str, model: &str, tag: &str) -> String {
    match (registry, namespace) {
        ("registry.ollama.ai", "library") => format!("{model}:{tag}"),
        ("registry.ollama.ai", ns) => format!("{ns}/{model}:{tag}"),
        (r, ns) => format!("{r}/{ns}/{model}:{tag}"),
    }
}

/// Model families that see images by name, for Ollama models before Ollama runs.
fn looks_like_vision(name: &str) -> bool {
    let n = name.to_lowercase();
    ["llava", "vision", "-vl", "vl:", "gemma3", "gemma4", "minicpm-v", "moondream", "pixtral", "mistral-small3", "llama4", "internvl", "smolvlm"].iter().any(|k| n.contains(k))
}

/// Files under `dir`, exactly `depth` folders down, with the folder names on the way.
fn files_under(dir: &Path, depth: usize) -> Vec<(Vec<String>, PathBuf)> {
    let mut out = vec![];
    let mut stack = vec![(dir.to_path_buf(), vec![])];
    while let Some((d, parts)) = stack.pop() {
        let Ok(entries) = std::fs::read_dir(&d) else { continue };
        for e in entries.flatten() {
            let p = e.path();
            let mut parts: Vec<String> = parts.clone();
            parts.push(e.file_name().to_string_lossy().to_string());
            if p.is_dir() && parts.len() < depth {
                stack.push((p, parts));
            } else if p.is_file() && parts.len() == depth {
                out.push((parts, p));
            }
        }
    }
    out
}

/// LM Studio's models folders: its own setting if the models were moved, else where it puts them.
fn lm_studio_dirs() -> Vec<PathBuf> {
    let h = home();
    let mut d = vec![h.join(".lmstudio/models"), h.join(".cache/lm-studio/models")];
    if let Some(moved) = std::fs::read_to_string(h.join(".lmstudio/settings.json"))
        .ok()
        .and_then(|s| serde_json::from_str::<serde_json::Value>(&s).ok())
        .and_then(|v| v["downloadsFolder"].as_str().map(PathBuf::from))
    {
        d.insert(0, moved);
    }
    d.retain(|p| p.is_dir());
    d
}

/// LM Studio's models, read from its folders (its server isn't on): the model files it runs in
/// place, one candidate each, or one saying it has none.
fn lm_studio_models(lms: &Path) -> Vec<Candidate> {
    let mut out: Vec<Candidate> = vec![];
    for dir in lm_studio_dirs() {
        // <publisher>/<model folder>/<file>.gguf
        for (parts, path) in files_under(&dir, 3) {
            let file = parts.last().cloned().unwrap_or_default();
            if !file.to_lowercase().ends_with(".gguf") || file.to_lowercase().contains("mmproj") || later_part(&file) {
                continue;
            }
            let Ok(meta) = std::fs::metadata(&path) else { continue };
            if meta.len() < MIN_MODEL {
                continue;
            }
            let mut c = Candidate::new(Reach::LmStudio { lms: lms.to_path_buf() }, pretty_file_name(&file));
            // Its image part, beside it in the same folder.
            let folder = path.parent();
            c.sees = Some(folder.and_then(|f| std::fs::read_dir(f).ok()).is_some_and(|rd| rd.flatten().any(|e| e.file_name().to_string_lossy().to_lowercase().contains("mmproj"))));
            c.modified = meta.modified().ok();
            c.model = Some(file);
            out.push(c);
        }
    }
    if out.is_empty() {
        let mut c = Candidate::new(Reach::LmStudio { lms: lms.to_path_buf() }, "LM Studio".into());
        c.empty = true;
        out.push(c);
    }
    out
}

/// A later part of a model split across files ("-00002-of-00003"): the first part loads the rest.
fn later_part(file_name: &str) -> bool {
    let n = file_name.to_lowercase();
    let Some(i) = n.find("-of-") else { return false };
    let digits: Vec<char> = n[..i].chars().rev().take_while(|c| c.is_ascii_digit()).collect();
    digits.into_iter().rev().collect::<String>().parse::<u32>().is_ok_and(|part| part > 1)
}

fn is_quant(part: &str) -> bool {
    let u = part.to_uppercase();
    let after_q = u.strip_prefix("IQ").or_else(|| u.strip_prefix('Q'));
    after_q.is_some_and(|r| r.starts_with(|c: char| c.is_ascii_digit())) || matches!(u.as_str(), "F16" | "F32" | "BF16" | "FP16" | "GGUF" | "UD")
}

/// A file's name as Pano says it: "Meta-Llama-3-8B-Instruct.Q4_K_M.gguf" is "Meta Llama 3 8B
/// Instruct"; the quantization and split parts are left out.
fn pretty_file_name(file: &str) -> String {
    let stem = file.strip_suffix(".gguf").or_else(|| file.strip_suffix(".GGUF")).unwrap_or(file);
    let mut parts = vec![];
    for p in stem.split('-') {
        let p = match p.split_once('.') {
            Some((a, b)) if is_quant(b) => a,
            _ => p,
        };
        if p.is_empty() || is_quant(p) || p.eq_ignore_ascii_case("of") || (p.len() == 5 && p.chars().all(|c| c.is_ascii_digit())) {
            continue;
        }
        parts.push(p.replace('_', " "));
    }
    let name = parts.join(" ");
    if name.trim().is_empty() {
        stem.to_string()
    } else {
        name
    }
}

/// Lowercase letters and digits of a name, for matching a file to the id LM Studio gives it.
fn letters(s: &str) -> String {
    s.to_lowercase().chars().filter(|c| c.is_alphanumeric()).collect()
}

// --- Pairing ----------------------------------------------------------------------------------------

/// Why a found model couldn't be used.
#[derive(Debug)]
pub enum Problem {
    /// The program has no models.
    NoModels(&'static str),
    /// It didn't start, or didn't answer in time.
    WontStart,
    /// The program started but doesn't have the model that was chosen.
    NotThere(&'static str),
}

impl std::fmt::Display for Problem {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        match self {
            Problem::NoModels(p) => write!(f, "{p} has no models"),
            Problem::WontStart => write!(f, "it didn't start"),
            Problem::NotThere(p) => write!(f, "{p} doesn't have the model that was chosen"),
        }
    }
}

impl std::error::Error for Problem {}

/// Makes a found model ready, after the person's spoken yes to it: a running server as it is,
/// with the program listening there trusted from now on (local_trust.rs); Ollama or LM Studio
/// started hidden. Blocks while a program starts (up to 30 seconds), so call it off the window's
/// thread.
pub fn pair(c: &Candidate) -> anyhow::Result<Paired> {
    if c.empty {
        return Err(Problem::NoModels(c.program()).into());
    }
    let paired = match &c.reach {
        Reach::Running { url, .. } => {
            if let Some(o) = crate::local_trust::port_of(url).and_then(crate::local_trust::owner) {
                crate::local_trust::allow(&o);
            }
            Paired { url: url.clone(), model: c.model.clone().unwrap_or_default(), name: c.name.clone(), start: None, sees: c.sees }
        }
        Reach::Ollama { program } => {
            let ours = start_ollama(program)?;
            Paired { url: OLLAMA_URL.into(), model: c.model.clone().unwrap_or_default(), name: c.name.clone(), start: Some(Start::Ollama { program: program.clone() }).filter(|_| ours), sees: c.sees }
        }
        Reach::LmStudio { lms } => {
            let ours = start_lm_studio(lms)?;
            // LM Studio names its models its own way: the one whose id matches the file.
            let ids: Vec<String> = server_models("LM Studio", LM_STUDIO_URL).unwrap_or_default().into_iter().filter(|m| !m.empty).filter_map(|m| m.model).collect();
            let Some(id) = lm_studio_id(c.model.as_deref().unwrap_or(&c.name), &ids) else {
                stop_lm_studio();
                return Err(if ids.is_empty() { Problem::NoModels("LM Studio") } else { Problem::NotThere("LM Studio") }.into());
            };
            Paired { url: LM_STUDIO_URL.into(), model: id, name: c.name.clone(), start: Some(Start::LmStudio { lms: lms.clone() }).filter(|_| ours), sees: c.sees }
        }
    };
    crate::logs::append("local", &format!("paired {} at {}", paired.name, paired.url));
    Ok(paired)
}

/// LM Studio's id for the model file that was chosen, or None when it doesn't have it. Never another
/// model: the person said yes to this one.
fn lm_studio_id(file: &str, ids: &[String]) -> Option<String> {
    let file = letters(file.trim_end_matches(".gguf").trim_end_matches(".GGUF"));
    ids.iter().find(|id| file.contains(&letters(id.rsplit('/').next().unwrap_or(id))) || letters(id).contains(&file)).cloned()
}

/// Starts the program the paired model runs in, if Panoram started it before and it isn't
/// running (when Pano starts listening, engine.rs).
pub fn ensure_started(p: &Paired) {
    let Some(start) = &p.start else { return };
    if answers(&p.url) {
        return;
    }
    let r = match start {
        Start::Ollama { program } => start_ollama(&ollama_program().filter(|_| !program.is_file()).unwrap_or_else(|| program.clone())),
        Start::LmStudio { lms } => start_lm_studio(&lms_program().filter(|_| !lms.is_file()).unwrap_or_else(|| lms.clone())),
    };
    if let Err(e) = r {
        crate::logs::append("local", &format!("starting {} again: {e:#}", p.name));
    }
}

/// Ollama started by Panoram: its process. LM Studio's server started by Panoram: its `lms`.
static OLLAMA: Mutex<Option<Child>> = Mutex::new(None);
static LM_STUDIO: Mutex<Option<PathBuf>> = Mutex::new(None);

/// Whether `url` is Ollama or LM Studio that Panoram started and is still running.
pub fn started(url: &str) -> bool {
    let url = url.trim_end_matches('/');
    let base = |u: &str| url.starts_with(u);
    if base(OLLAMA_URL) {
        return OLLAMA.lock().ok().and_then(|mut o| o.as_mut().map(|c| matches!(c.try_wait(), Ok(None)))).unwrap_or(false);
    }
    base(LM_STUDIO_URL) && LM_STUDIO.lock().is_ok_and(|l| l.is_some())
}

/// Starts Ollama's server hidden, unless it's running already, and waits for it to say it's
/// listening (its own log line, read as it comes: no timer). True when Panoram started it.
fn start_ollama(program: &Path) -> anyhow::Result<bool> {
    if answers(OLLAMA_URL) {
        return Ok(false);
    }
    let mut child = crate::child::command(program).arg("serve").stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::piped()).spawn().map_err(|e| {
        crate::logs::append("local", &format!("starting Ollama: {e}"));
        anyhow::Error::from(Problem::WontStart)
    })?;
    let (ready, listening) = crossbeam_channel::bounded::<()>(1);
    if let Some(err) = child.stderr.take() {
        // Read to the end, so Ollama never stops on a full pipe; the first "Listening on" says it's up.
        std::thread::spawn(move || {
            for line in std::io::BufReader::new(err).lines().map_while(Result::ok) {
                if line.contains("Listening on") {
                    let _ = ready.try_send(());
                }
            }
        });
    }
    crate::logs::append("local", &format!("started Ollama (process {})", child.id()));
    if let Ok(mut o) = OLLAMA.lock() {
        *o = Some(child);
    }
    // Up when it says so; the reader ending first (Ollama quit) or 30 seconds is a failure.
    if listening.recv_timeout(PROGRAM_START).is_ok() && answers(OLLAMA_URL) {
        return Ok(true);
    }
    stop_ollama();
    Err(Problem::WontStart.into())
}

/// Starts LM Studio's server with its `lms` tool, unless it's on already. `lms` hands the server to
/// LM Studio and exits once it's up: its end is what's waited for. True when Panoram started it.
fn start_lm_studio(lms: &Path) -> anyhow::Result<bool> {
    if answers(LM_STUDIO_URL) {
        return Ok(false);
    }
    let mut child = crate::child::command(lms).args(["server", "start"]).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).spawn().map_err(|e| {
        crate::logs::append("local", &format!("starting LM Studio's server: {e}"));
        anyhow::Error::from(Problem::WontStart)
    })?;
    let (done, ended) = crossbeam_channel::bounded::<()>(1);
    std::thread::spawn(move || {
        let _ = child.wait();
        let _ = done.send(());
    });
    if ended.recv_timeout(PROGRAM_START).is_ok() && answers(LM_STUDIO_URL) {
        crate::logs::append("local", "started LM Studio's server");
        if let Ok(mut l) = LM_STUDIO.lock() {
            *l = Some(lms.to_path_buf());
        }
        return Ok(true);
    }
    Err(Problem::WontStart.into())
}

fn stop_ollama() {
    if let Some(mut child) = OLLAMA.lock().ok().and_then(|mut o| o.take()) {
        let _ = child.kill();
        let _ = child.wait();
        crate::logs::append("local", "stopped Ollama");
    }
}

/// Turns LM Studio's server off (the app, its models and its settings stay as they are).
fn stop_lm_studio() {
    if let Some(lms) = LM_STUDIO.lock().ok().and_then(|mut l| l.take()) {
        // Not waited for: quitting doesn't hang on it.
        if let Ok(mut c) = crate::child::command(lms).args(["server", "stop"]).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).spawn() {
            std::thread::spawn(move || c.wait());
        }
        crate::logs::append("local", "stopped LM Studio's server");
    }
}

/// On quitting: stops Ollama or LM Studio's server if Panoram started them this session; never one
/// the person (or another program) started.
pub fn stop_started() {
    stop_ollama();
    stop_lm_studio();
}

// --- What Pano says ---------------------------------------------------------------------------------

/// Before pairing: whether it's the one.
pub fn pair_question(c: &Candidate) -> String {
    format!("Is {} the one you'd like to pair?", c.name)
}

/// Said before starting a program, which takes a moment.
pub fn starting_line(c: &Candidate) -> Option<String> {
    (!matches!(c.reach, Reach::Running { .. })).then(|| format!("Starting {}.", c.program()))
}

/// Said when the model reads text only, so Pano can't see the screen with it.
pub fn text_only_line(name: &str) -> String {
    format!("Just so you know, {name} only reads text, so I won't be able to see your screen with it.")
}

/// Said when a found model couldn't be used.
pub fn problem_line(c: &Candidate, e: &anyhow::Error) -> String {
    match e.downcast_ref::<Problem>() {
        Some(Problem::NoModels(p)) => format!("{p} is on this computer, but it doesn't have any models yet."),
        Some(Problem::NotThere(p)) => format!("I couldn't find {m} in {p}.", m = c.name),
        _ => format!("I couldn't start {}.", c.program()),
    }
}

#[cfg(test)]
mod tests {
    /// The chosen file is matched to LM Studio's own id, and a file it doesn't have matches none,
    /// never its first model.
    #[test]
    fn lm_studio_pairs_only_the_chosen_model() {
        let ids = vec!["brook-7b-instruct".to_string(), "acme/ember-4b".to_string()];
        assert_eq!(super::lm_studio_id("ember-4b-it-Q4_K_M.gguf", &ids).as_deref(), Some("acme/ember-4b"));
        assert_eq!(super::lm_studio_id("Brook-7B-Instruct-Q4_K_M.gguf", &ids).as_deref(), Some("brook-7b-instruct"));
        assert_eq!(super::lm_studio_id("Cinder-3B-Instruct-Q4_K_M.gguf", &ids), None);
    }

    use super::*;

    #[test]
    fn nothing_before_the_terms() {
        assert!(discover_if(false).is_empty());
    }

    #[test]
    fn names_said_plainly() {
        assert_eq!(pretty_file_name("Meta-Llama-3-8B-Instruct.Q4_K_M.gguf"), "Meta Llama 3 8B Instruct");
        assert_eq!(pretty_file_name("gemma-3-12b-it-UD-Q4_K_XL.gguf"), "gemma 3 12b it");
        assert_eq!(pretty_file_name("Llama-3.3-70B-Instruct-Q4_K_M-00001-of-00002.gguf"), "Llama 3.3 70B Instruct");
        assert_eq!(pretty_model_name("llama3.2:latest"), "llama3.2");
        assert_eq!(pretty_model_name("hf.co/bartowski/gemma:4b"), "gemma 4b");
        assert_eq!(ollama_name("registry.ollama.ai", "library", "gemma3", "4b"), "gemma3:4b");
        assert_eq!(ollama_name("hf.co", "bartowski", "Llama-3.2-3B-GGUF", "Q4_K_M"), "hf.co/bartowski/Llama-3.2-3B-GGUF:Q4_K_M");
        assert!(later_part("Big-70B-Q4_K_M-00002-of-00002.gguf") && !later_part("Big-70B-Q4_K_M-00001-of-00002.gguf"));
    }

    #[test]
    fn ranking() {
        let c = |reach: Reach, name: &str, sees: Option<bool>, empty: bool| {
            let mut made = Candidate::new(reach, name.into());
            made.sees = sees;
            made.empty = empty;
            made
        };
        let mut list = vec![
            c(Reach::LmStudio { lms: "lms".into() }, "LM Studio", None, true),
            c(Reach::Ollama { program: "ollama".into() }, "llama3.2", None, false),
            c(Reach::Ollama { program: "ollama".into() }, "gemma3 4b", Some(true), false),
            c(Reach::Running { url: LM_STUDIO_URL.into(), program: "LM Studio" }, "mistral 7b", Some(false), false),
        ];
        rank(&mut list);
        let names: Vec<&str> = list.iter().map(|c| c.name.as_str()).collect();
        assert_eq!(names, ["mistral 7b", "gemma3 4b", "llama3.2", "LM Studio"]);
    }

    #[test]
    fn lines_sound_spoken() {
        let c = Candidate::new(Reach::Ollama { program: "ollama".into() }, "gemma3 4b".into());
        assert_eq!(pair_question(&c), "Is gemma3 4b the one you'd like to pair?");
        assert_eq!(starting_line(&c).as_deref(), Some("Starting Ollama."));
        let e = anyhow::Error::from(Problem::NoModels("Ollama"));
        assert_eq!(problem_line(&c, &e), "Ollama is on this computer, but it doesn't have any models yet.");
        let running = Candidate::new(Reach::Running { url: OLLAMA_URL.into(), program: "Ollama" }, "x".into());
        assert_eq!(starting_line(&running), None);
    }

    #[test]
    fn a_paired_model_round_trips_in_the_settings() {
        let p = Paired { url: OLLAMA_URL.into(), model: "gemma3:4b".into(), name: "gemma3 4b".into(), start: Some(Start::Ollama { program: "/usr/bin/ollama".into() }), sees: Some(true) };
        let text = serde_json::to_string(&p).unwrap();
        assert!(text.contains(r#""kind":"ollama""#), "{text}");
        assert_eq!(serde_json::from_str::<Paired>(&text).unwrap(), p);
    }

    /// What's on this computer, read only (nothing is started):
    /// `cargo test --profile quick -- --ignored --nocapture whats_here`.
    #[test]
    #[ignore]
    fn whats_here() {
        println!("Ollama: {:?}, lms: {:?}", ollama_program(), lms_program());
        for c in discover_if(true) {
            println!("{} | {:?} | sees {:?} | {:?} | empty {}", c.name, c.reach, c.sees, c.model, c.empty);
        }
    }
}

//! Models on this computer: finding a local server that speaks the OpenAI format (Ollama,
//! LM Studio, llama.cpp's server), so choosing "On this computer" needs no typing; and, once the
//! terms are agreed, models already on the computer but not running: Ollama or LM Studio
//! installed (started for the person), and model files (.gguf) in the usual folders, run by
//! Panoram's own llama-server (free_model.rs). [`discover`] lists them, [`connect`] makes one ready.

use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// The usual addresses, in the order they're tried: (name, OpenAI-compatible address).
const KNOWN: &[(&str, &str)] = &[
    ("Ollama", "http://localhost:11434/v1"),
    ("LM Studio", "http://localhost:1234/v1"),
    ("llama.cpp", "http://localhost:8080/v1"),
];

/// While nothing is found, look again this often: someone may be starting Ollama right now.
const RETRY: Duration = Duration::from_secs(4);

#[derive(Clone, PartialEq, Debug)]
pub enum Found {
    Looking,
    /// A server answered: its name and address.
    Server(&'static str, &'static str),
    Nothing,
}

/// Looks in the background when asked, and again every few seconds while nothing answers.
#[derive(Clone, Default)]
pub struct Finder {
    state: Arc<Mutex<Option<(Found, Instant)>>>,
}

impl Finder {
    pub fn get(&self, ctx: &eframe::egui::Context) -> Found {
        let Ok(mut s) = self.state.lock() else { return Found::Nothing };
        match s.as_ref() {
            Some((Found::Nothing, at)) if at.elapsed() >= RETRY => {}
            Some((f @ Found::Nothing, at)) => {
                ctx.request_repaint_after(RETRY.saturating_sub(at.elapsed()));
                return f.clone();
            }
            Some((f, _)) => return f.clone(),
            None => {}
        }
        // Keep showing "nothing" while looking again, so the window doesn't flicker.
        let shown = s.as_ref().map(|(f, _)| f.clone()).unwrap_or(Found::Looking);
        *s = Some((Found::Looking, Instant::now()));
        let (me, ctx) = (self.clone(), ctx.clone());
        std::thread::spawn(move || {
            let found = find().map(|(n, u)| Found::Server(n, u)).unwrap_or(Found::Nothing);
            if let Ok(mut s) = me.state.lock() {
                *s = Some((found, Instant::now()));
            }
            ctx.request_repaint();
        });
        shown
    }
}

/// The first known server that lists its models.
pub fn find() -> Option<(&'static str, &'static str)> {
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .timeout_global(Some(Duration::from_millis(800)))
        .http_status_as_error(false)
        .build()
        .into();
    KNOWN.iter().copied().find(|(_, url)| {
        agent
            .get(&format!("{url}/models"))
            .call()
            .is_ok_and(|r| r.status().is_success())
    })
}

// --- Models already on this computer ------------------------------------------------------------
//
// Only after the terms are agreed (owner, Dec 21, 2026): [`discover`] looks through the usual
// folders for model files and finds Ollama and LM Studio installed, and [`connect`] starts them.
// Nothing found is sent anywhere; the one chosen is kept in config.json so it starts again.

use crate::config::{Config, LocalStart, Provider};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::SystemTime;

const OLLAMA_URL: &str = "http://localhost:11434/v1";
const LM_STUDIO_URL: &str = "http://localhost:1234/v1";
/// How long the folder search may take.
const SEARCH_TIME: Duration = Duration::from_millis(2000);
/// How long a model program may take to answer once started.
const PROGRAM_START: Duration = Duration::from_secs(30);
/// Smaller .gguf files aren't models worth offering (test files, vocabularies).
const MIN_MODEL: u64 = 50_000_000;

/// Where a model was found, as Pano says it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Place {
    /// A server answering now: Ollama, LM Studio or llama.cpp.
    Running(&'static str),
    Ollama,
    LmStudio,
    Downloads,
    Documents,
    Desktop,
    /// A "models" folder in the home folder.
    HomeModels,
    HuggingFace,
    Gpt4All,
    LlamaCpp,
    Panoram,
}

impl Place {
    /// Said after the model's name: "Llama 3 8B in your Downloads folder".
    pub fn spoken(self) -> String {
        match self {
            Place::Running(p) => format!("running in {p}"),
            Place::Ollama => "in Ollama".into(),
            Place::LmStudio => "in LM Studio".into(),
            Place::Downloads => "in your Downloads folder".into(),
            Place::Documents => "in your Documents folder".into(),
            Place::Desktop => "on your desktop".into(),
            Place::HomeModels => "in your models folder".into(),
            Place::HuggingFace => "in your Hugging Face downloads".into(),
            Place::Gpt4All => "in GPT4All".into(),
            Place::LlamaCpp => "in llama.cpp's downloads".into(),
            Place::Panoram => "in Panoram's models folder".into(),
        }
    }

    /// Words a hint may use for the place.
    fn words(self) -> &'static str {
        match self {
            Place::Running("Ollama") | Place::Ollama => "ollama",
            Place::Running("LM Studio") | Place::LmStudio => "lm studio lmstudio",
            Place::Running(_) | Place::LlamaCpp => "llama.cpp llamacpp",
            Place::Downloads => "downloads download",
            Place::Documents => "documents",
            Place::Desktop => "desktop",
            Place::HomeModels => "models",
            Place::HuggingFace => "hugging face huggingface",
            Place::Gpt4All => "gpt4all",
            Place::Panoram => "panoram",
        }
    }
}

/// How a found model is reached.
#[derive(Clone, Debug, PartialEq)]
pub enum Kind {
    /// A server that answers now.
    Running { url: String },
    /// Ollama, installed but not running: started with `ollama serve`.
    Ollama { program: PathBuf },
    /// LM Studio, installed but its server isn't on: started with `lms server start`.
    LmStudio { lms: PathBuf },
    /// A model file, run with Panoram's own llama-server.
    File { model: PathBuf, mmproj: Option<PathBuf> },
}

/// A model found on this computer.
#[derive(Clone, Debug, PartialEq)]
pub struct Candidate {
    pub kind: Kind,
    /// Its name as Pano says it ("Llama 3.2 3B Instruct", "gemma3 4b").
    pub name: String,
    pub place: Place,
    /// The model to ask the server for (Ollama's or LM Studio's name), if the server has several.
    pub model: Option<String>,
    /// Size on disk, when known.
    pub size: Option<u64>,
    /// Whether it can see images, so the screen: Some(false) for a file without an image part
    /// or a server that says so; None when it can't be told until it runs.
    pub sees: Option<bool>,
    /// A program with no models yet (Ollama nothing pulled; a server listing none).
    pub empty: bool,
    /// The share of the hint's words it matched, 0 to 1 (0 with no hint).
    pub matched: f32,
    modified: Option<SystemTime>,
}

impl Candidate {
    fn new(kind: Kind, name: String, place: Place) -> Candidate {
        Candidate { kind, name, place, model: None, size: None, sees: None, empty: false, matched: 0.0, modified: None }
    }

    /// One phrase for it: "Llama 3.2 3B Instruct in your Downloads folder, 2.0 GB".
    // For setup's tools, which list what was found (the setup rework in engine.rs).
    #[allow(dead_code)]
    pub fn spoken(&self) -> String {
        match self.size {
            Some(s) => format!("{} {}, {}", self.name, self.place.spoken(), crate::free_model::gb(s)),
            None => format!("{} {}", self.name, self.place.spoken()),
        }
    }

    /// What a hint is compared with: the name, the model, the file's path and the place.
    fn haystack(&self) -> String {
        let path = match &self.kind {
            // The folders, not the file name: its quantization ("Q3_K_M") isn't the version.
            Kind::File { model, .. } => model.parent().map(|p| p.to_string_lossy().to_string()).unwrap_or_default(),
            Kind::Running { url } => url.clone(),
            Kind::Ollama { .. } | Kind::LmStudio { .. } => String::new(),
        };
        format!("{} {} {} {}", self.name, self.model.as_deref().unwrap_or(""), path, self.place.words())
    }
}

/// Models on this computer, best first: running servers, then installed programs, then model
/// files, with a hint's words first ("it's Llama 3 in my Downloads", "the Gemma one"). Nothing
/// until the terms are agreed. Takes about two seconds at most.
pub fn discover(hint: Option<&str>) -> Vec<Candidate> {
    discover_if(crate::agreement::accepted(), hint)
}

fn discover_if(agreed: bool, hint: Option<&str>) -> Vec<Candidate> {
    if !agreed {
        crate::logs::append("local", "not looking for models: the terms aren't agreed yet");
        return vec![];
    }
    let deadline = Instant::now() + SEARCH_TIME;
    let roots = roots(hint);
    let found = Arc::new(Mutex::new(Vec::new()));
    {
        let found = found.clone();
        // A slow drive can't hold up setup: what was found by the deadline is used.
        let _ = std::thread::Builder::new().name("model search".into()).spawn(move || search(&roots, deadline, &found));
    }
    let mut list = running();
    if !list.iter().any(|c| c.place == Place::Running("Ollama")) {
        if let Some(p) = ollama_program() {
            list.extend(ollama_models(&p));
        }
    }
    if !list.iter().any(|c| c.place == Place::Running("LM Studio")) {
        if let Some(lms) = lms_program() {
            list.push(Candidate::new(Kind::LmStudio { lms }, "LM Studio".into(), Place::LmStudio));
        }
    }
    while Instant::now() < deadline && Arc::strong_count(&found) > 1 {
        std::thread::sleep(Duration::from_millis(25));
    }
    let files = found.lock().map(|f| f.clone()).unwrap_or_default();
    list.extend(pair(files));
    let memory = crate::device::memory_total_mb().map(|m| m * 1_000_000);
    rank(&mut list, hint, memory);
    crate::logs::append("local", &format!("found {} model(s) on this computer", list.len()));
    list
}

/// Sorts best first: the hint's words, then models over empty programs, running over installed
/// over files, fitting in memory, seeing the screen, and the newest.
fn rank(list: &mut [Candidate], hint: Option<&str>, memory: Option<u64>) {
    let want = hint.map(hint_words).unwrap_or_default();
    for c in list.iter_mut() {
        c.matched = score(&want, &c.haystack());
    }
    let tier = |k: &Kind| match k {
        Kind::Running { .. } => 0,
        Kind::Ollama { .. } | Kind::LmStudio { .. } => 1,
        Kind::File { .. } => 2,
    };
    let fits = |c: &Candidate| match (c.size, memory) {
        (Some(s), Some(m)) => s + 1_500_000_000 <= m,
        _ => true,
    };
    list.sort_by(|a, b| {
        b.matched
            .total_cmp(&a.matched)
            .then(a.empty.cmp(&b.empty))
            .then(tier(&a.kind).cmp(&tier(&b.kind)))
            .then(fits(b).cmp(&fits(a)))
            .then((b.sees == Some(true)).cmp(&(a.sees == Some(true))))
            .then(b.modified.cmp(&a.modified))
    });
}

/// Words that say nothing about which model.
const FILLER: &[&str] = &[
    "a", "an", "the", "it", "its", "it's", "is", "s", "in", "on", "at", "my", "mine", "one", "ones", "model", "models", "file", "files",
    "folder", "called", "named", "that", "this", "i", "i'm", "have", "has", "got", "use", "using", "used", "from", "with", "think", "thing",
    "please", "of", "to", "and", "or", "point", "dot", "version", "ai", "local", "computer", "there", "should", "be", "maybe", "somewhere",
    "downloaded", "under", "inside", "try", "find", "look", "for", "can", "you", "me", "just", "um", "uh", "like", "probably",
];

fn number_word(w: &str) -> Option<&'static str> {
    Some(match w {
        "zero" => "0",
        "one" => "1",
        "two" => "2",
        "three" => "3",
        "four" => "4",
        "five" => "5",
        "six" => "6",
        "seven" => "7",
        "eight" => "8",
        "nine" => "9",
        "ten" => "10",
        "twelve" => "12",
        "fourteen" => "14",
        "twenty" => "20",
        "thirty" => "30",
        "seventy" => "70",
        _ => return None,
    })
}

/// Lowercase words, split where letters meet digits ("llama3" is "llama", "3"; "8b" is "8", "b").
fn words(s: &str) -> Vec<String> {
    let mut out = vec![];
    for w in s.to_lowercase().split(|c: char| !c.is_alphanumeric()).filter(|w| !w.is_empty()) {
        let mut cur = String::new();
        for ch in w.chars() {
            if let Some(last) = cur.chars().last() {
                if last.is_ascii_digit() != ch.is_ascii_digit() {
                    out.push(std::mem::take(&mut cur));
                }
            }
            cur.push(ch);
        }
        out.push(cur);
    }
    out
}

/// The words of a hint that can tell models apart, with number words as digits.
pub fn hint_words(hint: &str) -> Vec<String> {
    let lower = hint.to_lowercase().replace("it's", " ").replace("i'm", " ");
    let mut out: Vec<String> = vec![];
    for w in lower.split(|c: char| !c.is_alphanumeric()).filter(|w| !w.is_empty()) {
        if let Some(d) = number_word(w).filter(|_| w != "one") {
            out.push(d.to_string());
        } else if !FILLER.contains(&w) {
            out.extend(words(w));
        }
    }
    out.dedup();
    out
}

/// Edits between two short words (letters only, for a misheard name: "lama" for "llama").
fn close(a: &str, b: &str) -> bool {
    if a.len() < 4 || b.len() < 4 || a.len().abs_diff(b.len()) > 1 {
        return false;
    }
    let (a, b): (Vec<char>, Vec<char>) = (a.chars().collect(), b.chars().collect());
    let mut prev: Vec<usize> = (0..=b.len()).collect();
    for i in 1..=a.len() {
        let mut row = vec![i; b.len() + 1];
        for j in 1..=b.len() {
            row[j] = (prev[j] + 1).min(row[j - 1] + 1).min(prev[j - 1] + usize::from(a[i - 1] != b[j - 1]));
        }
        prev = row;
    }
    prev[b.len()] <= 1
}

/// The share of the hint's words found in `haystack`.
fn score(want: &[String], haystack: &str) -> f32 {
    if want.is_empty() {
        return 0.0;
    }
    let have = words(haystack);
    let hits = want
        .iter()
        .filter(|w| {
            if w.chars().all(|c| c.is_ascii_digit()) {
                have.iter().any(|h| h == *w)
            } else {
                have.iter().any(|h| h == *w || (w.len() >= 3 && h.starts_with(w.as_str())) || close(w, h))
            }
        })
        .count();
    hits as f32 / want.len() as f32
}

// --- Servers running now --------------------------------------------------------------------------

fn agent(ms: u64) -> ureq::Agent {
    ureq::Agent::config_builder().timeout_global(Some(Duration::from_millis(ms))).http_status_as_error(false).build().into()
}

fn get_json(url: &str) -> Option<serde_json::Value> {
    let mut r = agent(800).get(url).call().ok()?;
    if !r.status().is_success() {
        return None;
    }
    r.body_mut().read_json().ok()
}

fn answers(url: &str) -> bool {
    agent(800).get(&format!("{url}/models")).call().is_ok_and(|r| r.status().is_success())
}

/// The known servers that answer now, one candidate per model they offer, asked at once.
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
        let mut c = Candidate::new(Kind::Running { url: url.to_string() }, pretty_model_name(id), Place::Running(name));
        c.model = Some(id.to_string());
        c
    };
    let mut out: Vec<Candidate> = match name {
        "Ollama" => {
            let tags = get_json(&format!("{base}/api/tags")).unwrap_or_default();
            let size = |id: &str| tags["models"].as_array()?.iter().find(|m| m["name"] == id)?["size"].as_u64();
            ids.iter()
                .filter_map(|id| {
                    let caps = ollama_capabilities(base, id);
                    // Embedding models can't hold a conversation.
                    if caps.as_ref().is_some_and(|c| !c.iter().any(|x| x == "completion")) {
                        return None;
                    }
                    let mut c = one(id);
                    c.size = size(id);
                    c.sees = caps.map(|c| c.iter().any(|x| x == "vision"));
                    Some(c)
                })
                .collect()
        }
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
        let mut c = Candidate::new(Kind::Running { url: url.to_string() }, name.to_string(), Place::Running(name));
        c.empty = true;
        out.push(c);
    }
    Some(out)
}

/// What Ollama says a model can do ("completion", "vision", "tools", "embedding").
fn ollama_capabilities(base: &str, model: &str) -> Option<Vec<String>> {
    let mut r = agent(1500).post(&format!("{base}/api/show")).send_json(serde_json::json!({ "model": model })).ok()?;
    let v: serde_json::Value = r.body_mut().read_json().ok()?;
    Some(v["capabilities"].as_array()?.iter().filter_map(|c| c.as_str().map(String::from)).collect())
}

/// "llama3.2:latest" is "llama3.2"; "gemma3:4b" is "gemma3 4b".
fn pretty_model_name(id: &str) -> String {
    let id = id.rsplit('/').next().unwrap_or(id);
    id.trim_end_matches(":latest").replace(':', " ")
}

// --- Programs installed ---------------------------------------------------------------------------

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
    dirs::home_dir().unwrap_or_else(|| PathBuf::from("."))
}

/// Ollama's program, where its installers put it, or on the PATH.
pub fn ollama_program() -> Option<PathBuf> {
    let mut places = vec![];
    if cfg!(windows) {
        if let Some(d) = dirs::data_local_dir() {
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

/// Ollama's models, read from its folder (it isn't running): one candidate each, or one saying
/// it has none.
fn ollama_models(program: &Path) -> Vec<Candidate> {
    let mut out = vec![];
    for dir in ollama_dirs() {
        let manifests = dir.join("manifests");
        // manifests/<registry>/<namespace>/<model>/<tag>
        for (parts, path) in files_under(&manifests, 4) {
            let [registry, namespace, model, tag] = parts.as_slice() else { continue };
            let name = ollama_name(registry, namespace, model, tag);
            let Ok(text) = std::fs::read_to_string(&path) else { continue };
            let Ok(m) = serde_json::from_str::<serde_json::Value>(&text) else { continue };
            let layers = m["layers"].as_array().cloned().unwrap_or_default();
            let kind = |l: &serde_json::Value| l["mediaType"].as_str().unwrap_or("").to_string();
            if !layers.iter().any(|l| kind(l) == "application/vnd.ollama.image.model") || name.contains("embed") {
                continue;
            }
            let mut c = Candidate::new(Kind::Ollama { program: program.to_path_buf() }, pretty_model_name(&name), Place::Ollama);
            c.size = Some(layers.iter().filter_map(|l| l["size"].as_u64()).sum());
            let projector = layers.iter().any(|l| kind(l) == "application/vnd.ollama.image.projector");
            c.sees = (projector || looks_like_vision(&name)).then_some(true);
            c.modified = std::fs::metadata(&path).and_then(|m| m.modified()).ok();
            c.model = Some(name);
            out.push(c);
        }
    }
    if out.is_empty() {
        let mut c = Candidate::new(Kind::Ollama { program: program.to_path_buf() }, "Ollama".into(), Place::Ollama);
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
    ["llava", "vision", "-vl", "vl:", "open-modelvl", "open-model-vl", "open-modelvl", "open-model", "gemma3", "gemma4", "minicpm-v", "moondream", "pixtral", "mistral-small3", "llama4", "internvl", "smolvlm"]
        .iter()
        .any(|k| n.contains(k))
}

/// Files under `dir`, up to `depth` folders down, with the folder names on the way.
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

// --- Model files on disk ------------------------------------------------------------------------

/// A .gguf file seen while searching.
#[derive(Clone, Debug)]
struct Seen {
    path: PathBuf,
    size: u64,
    modified: Option<SystemTime>,
    place: Place,
}

/// The folders searched, how deep, and what Pano calls each. Documents and the desktop only when
/// the hint names them.
fn roots(hint: Option<&str>) -> Vec<(PathBuf, Place, usize)> {
    let h = home();
    let mut r = vec![
        (h.join(".lmstudio/models"), Place::LmStudio, 4),
        (h.join(".cache/lm-studio/models"), Place::LmStudio, 4),
    ];
    // LM Studio's own setting, if its models were moved.
    if let Some(d) = std::fs::read_to_string(h.join(".lmstudio/settings.json"))
        .ok()
        .and_then(|s| serde_json::from_str::<serde_json::Value>(&s).ok())
        .and_then(|v| v["downloadsFolder"].as_str().map(PathBuf::from))
    {
        r.push((d, Place::LmStudio, 4));
    }
    let hf = std::env::var_os("HF_HUB_CACHE")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HF_HOME").map(|d| PathBuf::from(d).join("hub")))
        .unwrap_or_else(|| h.join(".cache/huggingface/hub"));
    r.push((hf, Place::HuggingFace, 4));
    let llama = std::env::var_os("LLAMA_CACHE").map(PathBuf::from).or_else(|| dirs::cache_dir().map(|d| d.join("llama.cpp")));
    r.extend(llama.map(|d| (d, Place::LlamaCpp, 2)));
    r.extend(dirs::data_local_dir().map(|d| (d.join("nomic.ai/GPT4All"), Place::Gpt4All, 2)));
    r.extend(dirs::download_dir().map(|d| (d, Place::Downloads, 3)));
    r.push((h.join("models"), Place::HomeModels, 4));
    r.push((crate::config::models_dir(), Place::Panoram, 3));
    let said = hint.map(hint_words).unwrap_or_default();
    if said.iter().any(|w| w.starts_with("document")) {
        r.extend(dirs::document_dir().map(|d| (d, Place::Documents, 3)));
    }
    if said.iter().any(|w| w == "desktop") {
        r.extend(dirs::desktop_dir().map(|d| (d, Place::Desktop, 2)));
    }
    let mut seen = std::collections::HashSet::new();
    r.retain(|(d, _, _)| d.is_dir() && seen.insert(d.canonicalize().unwrap_or_else(|_| d.clone())));
    r
}

/// Folders never worth going into.
fn skip_dir(name: &str) -> bool {
    name.starts_with('.') || matches!(name, "node_modules" | "AppData" | "Library" | "$RECYCLE.BIN" | "System Volume Information" | "__pycache__" | "venv")
}

/// Walks the roots for .gguf files until the deadline, adding each to `found` as it goes (so a
/// search cut short still counts). Panoram's own free model is left out: setup offers it itself.
fn search(roots: &[(PathBuf, Place, usize)], deadline: Instant, found: &Mutex<Vec<Seen>>) {
    let free = crate::free_model::model_dir();
    for (root, place, depth) in roots {
        let mut stack = vec![(root.clone(), 0usize)];
        while let Some((dir, level)) = stack.pop() {
            if Instant::now() >= deadline {
                return;
            }
            if dir.starts_with(&free) {
                continue;
            }
            let Ok(entries) = std::fs::read_dir(&dir) else { continue };
            for e in entries.flatten() {
                let name = e.file_name().to_string_lossy().to_string();
                let Ok(ft) = e.file_type() else { continue };
                if ft.is_dir() {
                    if level + 1 < *depth && !skip_dir(&name) {
                        stack.push((e.path(), level + 1));
                    }
                    continue;
                }
                if !name.to_lowercase().ends_with(".gguf") {
                    continue;
                }
                // Follows links (the Hugging Face cache links its files).
                let Ok(meta) = std::fs::metadata(e.path()) else { continue };
                if let Ok(mut f) = found.lock() {
                    f.push(Seen { path: e.path(), size: meta.len(), modified: meta.modified().ok(), place: *place });
                }
            }
        }
    }
}

fn is_projector(file_name: &str) -> bool {
    file_name.to_lowercase().contains("mmproj")
}

/// A later part of a model split across files ("-00002-of-00003"): the first part loads the rest.
fn later_part(file_name: &str) -> bool {
    let n = file_name.to_lowercase();
    let Some(i) = n.find("-of-") else { return false };
    let digits: Vec<char> = n[..i].chars().rev().take_while(|c| c.is_ascii_digit()).collect();
    digits.into_iter().rev().collect::<String>().parse::<u32>().is_ok_and(|part| part > 1)
}

/// Model files with the image part in the same folder, if there is one; the same file found
/// twice (through a link) once.
fn pair(files: Vec<Seen>) -> Vec<Candidate> {
    let mut out: Vec<Candidate> = vec![];
    let mut keys = std::collections::HashSet::new();
    for f in files.iter() {
        let name = f.path.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
        if is_projector(&name) || f.size < MIN_MODEL || later_part(&name) {
            continue;
        }
        if !keys.insert(f.path.canonicalize().unwrap_or_else(|_| f.path.clone())) {
            continue;
        }
        let folder = f.path.parent();
        let projectors: Vec<&Path> = files
            .iter()
            .filter(|p| p.path.parent() == folder && p.path.file_name().is_some_and(|n| is_projector(&n.to_string_lossy())))
            .map(|p| p.path.as_path())
            .collect();
        let mmproj = pick_projector(&name, &projectors);
        let mut c = Candidate::new(Kind::File { model: f.path.clone(), mmproj: mmproj.clone() }, pretty_file_name(&name), f.place);
        c.size = Some(f.size);
        c.sees = Some(mmproj.is_some());
        c.modified = f.modified;
        out.push(c);
    }
    out
}

/// The image part for a model, from those in its folder: the one sharing most of its name's
/// words ("mmproj-open-model-4B-Q8_0" for "open-model-4B-Q4_K_M"), or the only one.
fn pick_projector(model: &str, projectors: &[&Path]) -> Option<PathBuf> {
    let mine = words(&pretty_file_name(model));
    projectors
        .iter()
        .map(|p| {
            let theirs = words(&p.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default());
            (mine.iter().filter(|w| theirs.contains(w)).count(), *p)
        })
        .max_by_key(|(n, _)| *n)
        .filter(|(n, _)| *n > 0 || projectors.len() == 1)
        .map(|(_, p)| p.to_path_buf())
}

fn is_quant(part: &str) -> bool {
    let u = part.to_uppercase();
    let after_q = u.strip_prefix("IQ").or_else(|| u.strip_prefix('Q'));
    after_q.is_some_and(|r| r.starts_with(|c: char| c.is_ascii_digit()))
        || matches!(u.as_str(), "F16" | "F32" | "BF16" | "FP16" | "GGUF" | "UD")
}

/// A file's name as Pano says it: "Meta-Llama-3-8B-Instruct.Q4_K_M.gguf" is "Meta Llama 3 8B
/// Instruct"; the quantization and split parts are left out.
fn pretty_file_name(file: &str) -> String {
    let stem = file.strip_suffix(".gguf").or_else(|| file.strip_suffix(".GGUF")).unwrap_or(file);
    let mut parts = vec![];
    for p in stem.split('-') {
        // "Instruct.Q4_K_M": the part before a quantization tag.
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

// --- Connecting -----------------------------------------------------------------------------------

/// Why a found model couldn't be used, so Pano can say it plainly.
#[derive(Debug)]
pub enum Problem {
    /// Ollama or LM Studio has no models (to download or load one there first).
    NoModels(&'static str),
    /// Running a file needs llama.cpp's server, which isn't on the computer and couldn't be
    /// downloaded.
    NoEngine,
    /// It didn't start, or didn't answer in time.
    WontStart,
    /// The terms aren't agreed yet.
    NotAgreed,
}

impl std::fmt::Display for Problem {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        match self {
            Problem::NoModels(p) => write!(f, "{p} has no models"),
            Problem::NoEngine => write!(f, "llama.cpp's server isn't installed and couldn't be downloaded"),
            Problem::WontStart => write!(f, "it didn't start"),
            Problem::NotAgreed => write!(f, "the terms aren't agreed yet"),
        }
    }
}

impl std::error::Error for Problem {}

/// The model chosen by the last [`connect`], kept in the settings by [`remember`].
static CHOSEN: Mutex<Option<Option<String>>> = Mutex::new(None);

/// Makes a found model ready and returns its OpenAI-compatible address: a running server as it
/// is; Ollama or LM Studio started (up to 30 s); a file started with Panoram's own llama-server
/// (installing that from the first download, or downloading it, if needed). Blocks while it
/// starts, so call it off the UI thread. Starting anything needs the terms agreed.
pub fn connect(c: &Candidate) -> Result<String, anyhow::Error> {
    let program = |p: &'static str| -> Result<(), anyhow::Error> {
        if c.empty {
            return Err(Problem::NoModels(p).into());
        }
        Ok(())
    };
    let url = match &c.kind {
        Kind::Running { url } => {
            if let Place::Running(p) = c.place {
                program(p)?;
            }
            url.clone()
        }
        _ if !crate::agreement::accepted() => return Err(Problem::NotAgreed.into()),
        Kind::Ollama { program: exe } => {
            let url = start_ollama(exe)?;
            if c.empty || server_models("Ollama", OLLAMA_URL).is_some_and(|l| l.iter().all(|m| m.empty)) {
                stop_ollama();
                return Err(Problem::NoModels("Ollama").into());
            }
            url
        }
        Kind::LmStudio { lms } => {
            let url = start_lm_studio(lms)?;
            if server_models("LM Studio", LM_STUDIO_URL).is_some_and(|l| l.iter().all(|m| m.empty)) {
                stop_lm_studio();
                return Err(Problem::NoModels("LM Studio").into());
            }
            url
        }
        Kind::File { model, mmproj } => {
            if let Err(e) = crate::free_model::ensure_engine() {
                crate::logs::append("local", &format!("installing llama.cpp: {e:#}"));
                return Err(Problem::NoEngine.into());
            }
            crate::free_model::start_weights(&crate::free_model::Weights::file(model, mmproj.as_deref())).map_err(|e| {
                crate::logs::append("local", &format!("starting {}: {e:#}", model.display()));
                anyhow::Error::from(Problem::WontStart)
            })?
        }
    };
    // Only one model runs at a time: Panoram's own server stops when another is chosen.
    if !matches!(c.kind, Kind::File { .. }) {
        crate::free_model::stop_engine();
    }
    if let Ok(mut m) = CHOSEN.lock() {
        *m = Some(c.model.clone());
    }
    crate::logs::append("local", &format!("connected {} at {url}", c.name));
    Ok(url)
}

/// Keeps a connection to `url` in the settings (connect.rs `apply`): whether Panoram starts it
/// when it opens, what it starts, and the model chosen on a server with several.
pub fn remember(cfg: &mut Config, url: &str) {
    cfg.free_model = crate::free_model::is_ours(url);
    cfg.local_start = if !cfg.free_model {
        None
    } else if crate::free_model::running_url().as_deref() == Some(url) {
        crate::free_model::running_weights().filter(|w| !w.is_free()).map(|w| LocalStart::File { model: w.model, mmproj: w.mmproj })
    } else {
        started_program(url)
    };
    if let Some(Some(model)) = CHOSEN.lock().ok().and_then(|mut m| m.take()) {
        cfg.agent_models.insert(Provider::Local, model);
    }
}

/// Starts a program kept in the settings, when Panoram opens (free_model.rs `start`).
pub fn start_program(p: &LocalStart) -> Result<String, anyhow::Error> {
    match p {
        LocalStart::Ollama { program } => start_ollama(&ollama_program().filter(|_| !program.is_file()).unwrap_or_else(|| program.clone())),
        LocalStart::LmStudio { lms } => start_lm_studio(&lms_program().filter(|_| !lms.is_file()).unwrap_or_else(|| lms.clone())),
        LocalStart::File { model, mmproj } => crate::free_model::start_weights(&crate::free_model::Weights::file(model, mmproj.as_deref())),
    }
}

/// Ollama started by Panoram: its process. LM Studio's server started by Panoram: its `lms`.
static OLLAMA: Mutex<Option<(Child, PathBuf)>> = Mutex::new(None);
static LM_STUDIO: Mutex<Option<PathBuf>> = Mutex::new(None);

/// Whether `url` is Ollama or LM Studio that Panoram started and is still running.
pub fn started(url: &str) -> bool {
    started_program(url).is_some()
}

fn started_program(url: &str) -> Option<LocalStart> {
    if url == OLLAMA_URL {
        let mut o = OLLAMA.lock().ok()?;
        let (child, program) = o.as_mut()?;
        return matches!(child.try_wait(), Ok(None)).then(|| LocalStart::Ollama { program: program.clone() });
    }
    if url == LM_STUDIO_URL {
        return LM_STUDIO.lock().ok()?.clone().map(|lms| LocalStart::LmStudio { lms });
    }
    None
}

/// Waits until `url` answers, up to [`PROGRAM_START`]; `alive` says whether to keep waiting.
fn wait_for(url: &str, alive: impl Fn() -> bool) -> bool {
    let t = Instant::now();
    while t.elapsed() < PROGRAM_START {
        if answers(url) {
            return true;
        }
        if !alive() {
            return false;
        }
        std::thread::sleep(Duration::from_millis(300));
    }
    false
}

/// Starts Ollama's server, hidden (no window), unless it's running already.
fn start_ollama(program: &Path) -> Result<String, anyhow::Error> {
    if answers(OLLAMA_URL) {
        return Ok(OLLAMA_URL.into());
    }
    let mut cmd = Command::new(program);
    cmd.arg("serve").stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
    crate::free_model::no_window(&mut cmd);
    let child = cmd.spawn().map_err(|e| {
        crate::logs::append("local", &format!("starting Ollama: {e}"));
        anyhow::Error::from(Problem::WontStart)
    })?;
    crate::logs::append("local", &format!("started Ollama (pid {})", child.id()));
    if let Ok(mut o) = OLLAMA.lock() {
        *o = Some((child, program.to_path_buf()));
    }
    let alive = || OLLAMA.lock().ok().and_then(|mut o| o.as_mut().map(|(c, _)| matches!(c.try_wait(), Ok(None)))).unwrap_or(false);
    if wait_for(OLLAMA_URL, alive) {
        return Ok(OLLAMA_URL.into());
    }
    stop_ollama();
    Err(Problem::WontStart.into())
}

/// Starts LM Studio's server with its `lms` tool, unless it's on already.
fn start_lm_studio(lms: &Path) -> Result<String, anyhow::Error> {
    if answers(LM_STUDIO_URL) {
        return Ok(LM_STUDIO_URL.into());
    }
    let mut cmd = Command::new(lms);
    cmd.args(["server", "start"]).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
    crate::free_model::no_window(&mut cmd);
    // `lms` hands the server to LM Studio and exits.
    let mut child = cmd.spawn().map_err(|e| {
        crate::logs::append("local", &format!("starting LM Studio's server: {e}"));
        anyhow::Error::from(Problem::WontStart)
    })?;
    std::thread::spawn(move || child.wait());
    if wait_for(LM_STUDIO_URL, || true) {
        crate::logs::append("local", "started LM Studio's server");
        if let Ok(mut l) = LM_STUDIO.lock() {
            *l = Some(lms.to_path_buf());
        }
        return Ok(LM_STUDIO_URL.into());
    }
    Err(Problem::WontStart.into())
}

fn stop_ollama() {
    if let Some((mut child, _)) = OLLAMA.lock().ok().and_then(|mut o| o.take()) {
        let _ = child.kill();
        let _ = child.wait();
        crate::logs::append("local", "stopped Ollama");
    }
}

/// Turns LM Studio's server off (the app, its models and its settings stay as they are).
fn stop_lm_studio() {
    if let Some(lms) = LM_STUDIO.lock().ok().and_then(|mut l| l.take()) {
        let mut cmd = Command::new(lms);
        cmd.args(["server", "stop"]).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
        crate::free_model::no_window(&mut cmd);
        // Not waited for: quitting doesn't hang on it.
        if let Ok(mut c) = cmd.spawn() {
            std::thread::spawn(move || c.wait());
        }
        crate::logs::append("local", "stopped LM Studio's server");
    }
}

/// On quitting: stops Ollama or LM Studio's server if Panoram started them this session, as it
/// does its own; never one the person (or another program) started.
pub fn stop_started() {
    stop_ollama();
    stop_lm_studio();
}

// --- What Pano says -------------------------------------------------------------------------------

/// Said before starting something that takes a moment.
pub fn starting_line(c: &Candidate) -> String {
    match c.kind {
        Kind::Running { .. } => format!("Connecting to {}.", c.name),
        Kind::Ollama { .. } | Kind::LmStudio { .. } if c.model.is_none() => format!("I found {}. Starting it up.", c.name),
        Kind::Ollama { .. } | Kind::LmStudio { .. } => format!("I found {} {}. Starting it up.", c.name, c.place.spoken()),
        Kind::File { .. } => format!("I found {} {}. Starting it up, this can take a minute.", c.name, c.place.spoken()),
    }
}

/// Said when the model reads text only, so Pano can't see the screen with it.
pub fn text_only_line(c: &Candidate) -> String {
    format!("Just so you know, {} only reads text, so I won't be able to see your screen with it.", c.name)
}

/// Said when a found model couldn't be used.
pub fn problem_line(c: &Candidate, e: &anyhow::Error) -> String {
    match e.downcast_ref::<Problem>() {
        Some(Problem::NoModels(p)) => format!("{p} is on this computer, but it doesn't have any models yet."),
        Some(Problem::NoEngine) => format!("I found {}, but I need to download a small program to run it, and I can't reach the internet right now.", c.name),
        Some(Problem::NotAgreed) => "I can look for models on this computer once you've agreed to the terms.".into(),
        _ => format!("I couldn't start {}.", c.name),
    }
}

/// What was found, as one spoken line ending in a question: "I found three: A, B and C. Which
/// one should I use?" For setup's tools, like [`Candidate::spoken`].
#[allow(dead_code)]
pub fn list_line(found: &[Candidate]) -> String {
    let usable: Vec<&Candidate> = found.iter().filter(|c| !c.empty).take(4).collect();
    match usable.as_slice() {
        [] => "I didn't find a model on this computer.".into(),
        [one] => format!("I found {}. Should I use it?", one.spoken()),
        many => {
            let names: Vec<String> = many.iter().map(|c| c.spoken()).collect();
            let (last, rest) = names.split_last().unwrap_or((&names[0], &[]));
            let count = ["", "one", "two", "three", "four"][many.len()];
            format!("I found {count}: {}, and {last}. Which one should I use?", rest.join("; "))
        }
    }
}

/// Whether Panoram may use the server running at `url` (local_trust.rs): it started it, the
/// person said yes to the program listening there before, or says yes now. `confirm` asks the
/// question out loud and returns the answer.
fn trusted(url: &str, say: &dyn Fn(&str), confirm: &dyn Fn(&str) -> bool) -> bool {
    use crate::local_trust::Trust;
    match crate::local_trust::check(url) {
        Trust::Ours | Trust::Yes | Trust::Nobody => true,
        Trust::Ask(owner) => {
            if confirm(&crate::local_trust::question(&owner)) {
                crate::local_trust::allow(&owner);
                true
            } else {
                crate::logs::append("local", &format!("the person said no to the model server from {}", owner.name()));
                say("Okay, I won't use it.");
                false
            }
        }
    }
}

/// Setup's quick path (engine.rs): the best model on this computer (the one they named first, if
/// they did), started if it needs to be, with what Pano says along the way given to `say`. None
/// (anything worth saying already said) when there's none, so setup can offer the free model.
/// Before the terms are agreed, only a server already running is used. A server Panoram didn't
/// start is used only after a yes to `confirm`, asked once per program.
pub fn connect_best(say: &dyn Fn(&str), confirm: &dyn Fn(&str) -> bool) -> Option<String> {
    // What they called it ("the Llama one in LM Studio"), heard by the setup model (setup_ai.rs);
    // taken either way, so it's never used for a later search.
    let hint = crate::setup_ai::take_local_hint();
    if !crate::agreement::accepted() {
        let (_, url) = find()?;
        return trusted(url, say, confirm).then(|| url.to_string());
    }
    let found = discover(hint.as_deref());
    let mut declined: Vec<String> = vec![];
    for c in found.iter().filter(|c| !c.empty).take(3) {
        if let Kind::Running { url } = &c.kind {
            if declined.contains(url) {
                continue;
            }
            if !trusted(url, say, confirm) {
                declined.push(url.clone());
                continue;
            }
        }
        if !matches!(c.kind, Kind::Running { .. }) {
            say(&starting_line(c));
        }
        match connect(c) {
            // Ollama or LM Studio was already running, started by someone else: asked like any
            // other server Panoram didn't start.
            Ok(url) if matches!(c.kind, Kind::Ollama { .. } | Kind::LmStudio { .. }) && !trusted(&url, say, confirm) => {
                declined.push(url);
            }
            Ok(url) => {
                let sees = c.sees.or_else(|| {
                    let name = match c.place {
                        Place::Running(n) => n,
                        Place::Ollama => "Ollama",
                        Place::LmStudio => "LM Studio",
                        _ => "llama.cpp",
                    };
                    let known = KNOWN.iter().find(|(n, _)| *n == name)?;
                    server_models(known.0, known.1)?.into_iter().find(|m| m.model == c.model)?.sees
                });
                if sees == Some(false) {
                    say(&text_only_line(c));
                }
                return Some(url);
            }
            Err(e) => say(&problem_line(c, &e)),
        }
    }
    if let Some(c) = found.iter().find(|c| c.empty).filter(|_| !found.iter().any(|c| !c.empty)) {
        let program = match c.place {
            Place::Running(p) => p,
            Place::LmStudio => "LM Studio",
            _ => "Ollama",
        };
        say(&problem_line(c, &Problem::NoModels(program).into()));
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    fn file(path: &str, size: u64, place: Place) -> Seen {
        Seen { path: PathBuf::from(path), size, modified: None, place }
    }

    #[test]
    fn nothing_before_the_terms() {
        assert!(discover_if(false, None).is_empty());
        assert!(discover_if(false, Some("the Llama one in my Downloads")).is_empty());
    }

    #[test]
    fn hints_keep_the_words_that_matter() {
        assert_eq!(hint_words("it's Llama 3 in my Downloads"), ["llama", "3", "downloads"]);
        assert_eq!(hint_words("the Gemma one"), ["gemma"]);
        assert_eq!(hint_words("Llama three point two"), ["llama", "3", "2"]);
        assert_eq!(hint_words("I think it's called open-model"), ["open-model", "2", "5"]);
    }

    #[test]
    fn hints_match_names_paths_and_places() {
        let w = hint_words("it's Llama 3 in my Downloads");
        let found = |path: &str| {
            let name = pretty_file_name(path.rsplit('/').next().unwrap());
            Candidate::new(Kind::File { model: PathBuf::from(path), mmproj: None }, name, Place::Downloads).haystack()
        };
        assert_eq!(score(&w, &found("C:/Users/a/Downloads/Meta-Llama-3-8B-Instruct.Q4_K_M.gguf")), 1.0);
        // Llama 2 is a weaker match, and the quantization's digits don't count as the version.
        let two = score(&w, &found("C:/Users/a/Downloads/llama-2-13b.Q3_K_M.gguf"));
        assert!(two > 0.0 && two < 1.0, "{two}");
        // "llama3.2:latest" (Ollama's way) still matches "Llama 3".
        assert_eq!(score(&hint_words("llama 3"), "llama3.2 llama3.2:latest ollama"), 1.0);
        // A misheard name.
        assert_eq!(score(&hint_words("the lama one"), "Llama 3"), 1.0);
        assert_eq!(score(&hint_words("the Gemma one"), "open-model 4B"), 0.0);
        assert_eq!(score(&hint_words("the one in LM Studio"), "Mistral 7B lm studio lmstudio"), 1.0);
    }

    #[test]
    fn file_names_said_plainly() {
        assert_eq!(pretty_file_name("Meta-Llama-3-8B-Instruct.Q4_K_M.gguf"), "Meta Llama 3 8B Instruct");
        assert_eq!(pretty_file_name("open-model-4B-Q4_K_M.gguf"), "open-model 4B");
        assert_eq!(pretty_file_name("gemma-3-12b-it-UD-Q4_K_XL.gguf"), "gemma 3 12b it");
        assert_eq!(pretty_file_name("Llama-3.3-70B-Instruct-Q4_K_M-00001-of-00002.gguf"), "Llama 3.3 70B Instruct");
        assert_eq!(pretty_model_name("llama3.2:latest"), "llama3.2");
        assert_eq!(pretty_model_name("hf.co/bartowski/gemma:4b"), "gemma 4b");
        assert_eq!(ollama_name("registry.ollama.ai", "library", "gemma3", "4b"), "gemma3:4b");
        assert_eq!(ollama_name("hf.co", "bartowski", "Llama-3.2-3B-GGUF", "Q4_K_M"), "hf.co/bartowski/Llama-3.2-3B-GGUF:Q4_K_M");
    }

    #[test]
    fn image_parts_pair_with_their_model() {
        let gb = 2_000_000_000;
        let found = pair(vec![
            file("/m/open-model/open-model-4B-Q4_K_M.gguf", gb, Place::HomeModels),
            file("/m/open-model/mmproj-open-model-4B-Q8_0.gguf", 300_000_000, Place::HomeModels),
            file("/m/open-model/mmproj-Gemma-3-4B-f16.gguf", 300_000_000, Place::HomeModels),
            file("/m/llama/Llama-3.2-3B-Instruct-Q4_K_M.gguf", gb, Place::HomeModels),
            // A vocabulary file, and the second part of a split model: not offered.
            file("/m/llama/ggml-vocab-llama.gguf", 2_000_000, Place::HomeModels),
            file("/m/big/Big-70B-Q4_K_M-00002-of-00002.gguf", gb, Place::HomeModels),
            file("/m/big/Big-70B-Q4_K_M-00001-of-00002.gguf", gb, Place::HomeModels),
            // LM Studio's own naming: the only image part in the folder.
            file("/m/lms/gemma-3-4b-it-Q4_K_M.gguf", gb, Place::LmStudio),
            file("/m/lms/mmproj-model-f16.gguf", 800_000_000, Place::LmStudio),
        ]);
        let get = |n: &str| found.iter().find(|c| c.name == n).unwrap_or_else(|| panic!("{n} in {found:?}"));
        let mm = |c: &Candidate| match &c.kind {
            Kind::File { mmproj, .. } => mmproj.clone(),
            _ => None,
        };
        assert_eq!(found.len(), 4, "{found:?}");
        assert_eq!(mm(get("open-model 4B")), Some(PathBuf::from("/m/open-model/mmproj-open-model-4B-Q8_0.gguf")));
        assert_eq!(get("open-model 4B").sees, Some(true));
        assert_eq!(mm(get("Llama 3.2 3B Instruct")), None);
        assert_eq!(get("Llama 3.2 3B Instruct").sees, Some(false));
        assert_eq!(mm(get("gemma 3 4b it")), Some(PathBuf::from("/m/lms/mmproj-model-f16.gguf")));
        assert!(found.iter().any(|c| c.name == "Big 70B"));
        assert!(later_part("Big-70B-Q4_K_M-00002-of-00002.gguf") && !later_part("Big-70B-Q4_K_M-00001-of-00002.gguf"));
        assert!(later_part("x-00011-of-00012.gguf"));
    }

    #[test]
    fn ranking() {
        let gb = 1_000_000_000;
        let c = |kind: Kind, name: &str, place: Place, size: u64, sees: Option<bool>| {
            let mut made = Candidate::new(kind, name.into(), place);
            made.size = Some(size);
            made.sees = sees;
            made
        };
        let f = |p: &str| Kind::File { model: PathBuf::from(p), mmproj: None };
        let mut list = vec![
            c(f("/d/Llama-3-8B.gguf"), "Llama 3 8B", Place::Downloads, 5 * gb, Some(false)),
            c(f("/d/open-model-9B.gguf"), "open-model 9B", Place::Downloads, 6 * gb, Some(true)),
            c(f("/d/Huge-70B.gguf"), "Huge 70B", Place::Downloads, 40 * gb, Some(true)),
            c(Kind::Ollama { program: "ollama".into() }, "gemma3 4b", Place::Ollama, 3 * gb, Some(true)),
            c(Kind::Running { url: OLLAMA_URL.into() }, "Ollama", Place::Running("Ollama"), 0, None),
        ];
        list[4].empty = true;
        list[4].size = None;
        // No hint: a program with a model, then files that fit in 16 GB (seeing the screen
        // first), the one too big for it, and an empty server last.
        rank(&mut list, None, Some(16 * gb));
        let names: Vec<&str> = list.iter().map(|c| c.name.as_str()).collect();
        assert_eq!(names, ["gemma3 4b", "open-model 9B", "Llama 3 8B", "Huge 70B", "Ollama"]);
        // A hint wins over everything else.
        rank(&mut list, Some("it's Llama 3 in my Downloads"), Some(16 * gb));
        assert_eq!(list[0].name, "Llama 3 8B");
        assert_eq!(list[0].matched, 1.0);
        rank(&mut list, Some("the Gemma one"), Some(16 * gb));
        assert_eq!(list[0].name, "gemma3 4b");
    }

    #[test]
    fn lines_sound_spoken() {
        let mut c = Candidate::new(Kind::File { model: "/d/x.gguf".into(), mmproj: None }, "Llama 3 8B".into(), Place::Downloads);
        c.size = Some(4_900_000_000);
        assert_eq!(starting_line(&c), "I found Llama 3 8B in your Downloads folder. Starting it up, this can take a minute.");
        assert_eq!(list_line(&[c.clone()]), "I found Llama 3 8B in your Downloads folder, 4.9 GB. Should I use it?");
        let mut d = c.clone();
        d.name = "gemma3 4b".into();
        d.place = Place::Ollama;
        d.size = None;
        assert_eq!(list_line(&[c.clone(), d]), "I found two: Llama 3 8B in your Downloads folder, 4.9 GB, and gemma3 4b in Ollama. Which one should I use?");
        let e = anyhow::Error::from(Problem::NoModels("Ollama"));
        assert_eq!(problem_line(&c, &e), "Ollama is on this computer, but it doesn't have any models yet.");
        for line in [starting_line(&c), text_only_line(&c), problem_line(&c, &e), list_line(&[])] {
            // Any wording works: no "say ..." (WRITING.md, "Don't script what people say").
            assert!(!line.contains('"') && !line.to_lowercase().contains("say "), "{line}");
        }
    }

    /// A model file run with Panoram's own llama-server, as setup does it: the free model's files,
    /// hard-linked into another folder so they're a file found on the computer, paired, started,
    /// asked, kept in the settings as a found file, and stopped (even if a check fails).
    /// `cargo test --profile quick -- --ignored --nocapture found_file_end_to_end`.
    #[test]
    #[ignore]
    fn found_file_end_to_end() {
        struct Stop;
        impl Drop for Stop {
            fn drop(&mut self) {
                crate::free_model::stop();
            }
        }
        let _stop = Stop;
        crate::agreement::set_accepted(true);
        let free = crate::free_model::Weights::free();
        let dir = std::env::temp_dir().join("panoram-found-file");
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let mut seen = vec![];
        for f in [free.model.clone(), free.mmproj.clone().unwrap()] {
            let to = dir.join(f.file_name().unwrap());
            std::fs::hard_link(&f, &to).unwrap();
            seen.push(Seen { size: std::fs::metadata(&to).unwrap().len(), path: to, modified: None, place: Place::Downloads });
        }
        let found = pair(seen);
        assert_eq!(found.len(), 1);
        let c = &found[0];
        println!("found: {} (sees {:?})", c.spoken(), c.sees);
        assert_eq!(c.sees, Some(true));
        let t = Instant::now();
        let url = connect(c).expect("started");
        println!("{url} answered after {:?}", t.elapsed());
        let mut cfg = Config::default();
        remember(&mut cfg, &url);
        assert!(cfg.free_model && !cfg.free_model_chosen(), "Panoram starts it again, as a found file");
        assert!(matches!(&cfg.local_start, Some(LocalStart::File { mmproj: Some(_), .. })), "{:?}", cfg.local_start);
        let mut r = ureq::post(&format!("{url}/chat/completions"))
            .send_json(serde_json::json!({ "model": "anything", "max_tokens": 20,
                "messages": [{ "role": "user", "content": "Say hello in three words." }] }))
            .unwrap();
        let v: serde_json::Value = r.body_mut().read_json().unwrap();
        println!("answered: {}", v["choices"][0]["message"]["content"]);
        crate::free_model::stop();
        assert!(!answers(&url));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// What's on this computer, read only (nothing is started):
    /// `cargo test --profile quick -- --ignored --nocapture whats_here`.
    #[test]
    #[ignore]
    fn whats_here() {
        println!("Ollama: {:?}, lms: {:?}", ollama_program(), lms_program());
        println!("roots: {:?}", roots(None).iter().map(|r| r.0.display().to_string()).collect::<Vec<_>>());
        let t = Instant::now();
        for c in discover_if(true, None) {
            println!("{} | {:?} | sees {:?} | {:?}", c.spoken(), c.kind, c.sees, c.model);
        }
        println!("took {:?}", t.elapsed());
    }
}

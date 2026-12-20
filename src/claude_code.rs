//! Claude Code, driven directly: the AI hands a coding request to the user's own Claude Code in a
//! project folder instead of clicking around its window. Claude Code works in the background
//! (`claude -p`, streaming its progress as JSON); Panoram shows what it's doing, says when it's
//! done, and continues the same conversation next time.
//!
//! Nothing it may do is limited, but every tool call it makes passes Panoram's check first (a
//! PreToolUse hook that is Panoram itself, `--claude-code-hook`). Ordinary work goes ahead;
//! anything destructive (guard.rs: deleting, extracting, running a program, giving access, …)
//! waits while Panoram asks the user, who answers in any words in their next request.
//!
//! Billing: Claude Code runs on the user's Anthropic API key, given through an `apiKeyHelper`, never
//! on their Claude subscription. Anthropic's terms don't allow other apps to drive a consumer
//! subscription, and Claude Code prefers a key helper to its claude.ai login (checked
//! 2026-12-19: the init event says `apiKeySource: apiKeyHelper`). The key reaches the helper in an
//! environment variable, never on a command line.

use crate::guard;
use crate::ui_state::UiHandle;
use anyhow::{anyhow, bail, Context, Result};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use crossbeam_channel::Sender;
use std::sync::{Arc, Condvar, Mutex, OnceLock};
use std::time::{Duration, Instant};

pub const TOOL_NAMES: &[&str] = &["claude_code", "claude_code_answer", "claude_code_stop"];

/// How long a question waits for the user before the answer is no.
const ASK_TIMEOUT: Duration = Duration::from_secs(30 * 60);

const START_DESC: &str = "Hand a coding request to Claude Code, the user's coding assistant, in a project folder. It reads and changes code, runs commands, tests and git there, and works in the background; Panoram tells the user what it finished, and asks them before anything destructive. Use it for any work on code or a software project, or whenever the user says to ask Claude Code; don't operate Claude Code's window by clicking. Pass the user's request in their words. After calling it, finish with one short sentence (\"I've asked Claude Code to …\"). By default it continues the last conversation in that folder, so a follow-up (\"now add tests\") needs no repeating.";
const ANSWER_DESC: &str = "Answer Claude Code's question about a destructive action (see <claude_code>). allow true when the user's request agrees in any words (yes, sure, go ahead, do it), false when they decline or want something else instead. Only for a question asked before this request.";
const STOP_DESC: &str = "Stop what Claude Code is doing in the background.";

pub fn tools() -> Vec<(&'static str, String, Value)> {
    vec![
        (
            "claude_code",
            START_DESC.into(),
            json!({
                "type": "object",
                "properties": {
                    "request": { "type": "string", "description": "What Claude Code should do, in the user's words, with any detail they gave." },
                    "folder": { "type": "string", "description": "The project: a full path, or a project's name from <claude_code> (\"panoram\"). Leave out to use the folder it last worked in." },
                    "new_conversation": { "type": "boolean", "description": "Start fresh instead of continuing the last conversation in that folder. Only when the user asks, or the request has nothing to do with the earlier work." }
                },
                "required": ["request"]
            }),
        ),
        (
            "claude_code_answer",
            ANSWER_DESC.into(),
            json!({ "type": "object", "properties": { "allow": { "type": "boolean" } }, "required": ["allow"] }),
        ),
        ("claude_code_stop", STOP_DESC.into(), json!({ "type": "object", "properties": {} })),
    ]
}

// --- State -------------------------------------------------------------------------------------

/// Counts the user's requests, so a yes only counts when it came after the question.
static TASK: AtomicU64 = AtomicU64::new(0);

/// Call at the start of every task.
pub fn new_task() {
    TASK.fetch_add(1, Ordering::Relaxed);
}

struct Running {
    folder: PathBuf,
    request: String,
    started: Instant,
    /// What it's doing now ("editing main.rs").
    now: String,
    child: Arc<Mutex<Child>>,
}

struct Ask {
    id: u64,
    why: String,
    detail: String,
    /// The request during which it was asked: only a later one may answer.
    task: u64,
    answer: Option<bool>,
}

struct Finished {
    folder: PathBuf,
    request: String,
    result: String,
    at: chrono::DateTime<chrono::Local>,
}

static RUNNING: Mutex<Option<Running>> = Mutex::new(None);
static ASKS: Mutex<Vec<Ask>> = Mutex::new(Vec::new());
static ANSWERED: Condvar = Condvar::new();
static LAST: Mutex<Option<Finished>> = Mutex::new(None);
static NEXT_ASK: AtomicU64 = AtomicU64::new(1);
/// How Panoram speaks up between requests: the window's log and captions, and the voice.
static VOICE: Mutex<Option<(UiHandle, Sender<String>)>> = Mutex::new(None);

/// A question before something destructive: shown in red until answered.
fn ask(text: &str) {
    if let Some((ui, speak)) = VOICE.lock().ok().and_then(|v| v.clone()) {
        ui.assistant(text.to_string());
        ui.confirm(text.to_string());
        let _ = speak.send(text.to_string());
    }
}

fn status(text: String) {
    if let Some((ui, _)) = VOICE.lock().ok().and_then(|v| v.clone()) {
        ui.status(text);
    }
}

fn log(text: String) {
    if let Some((ui, _)) = VOICE.lock().ok().and_then(|v| v.clone()) {
        ui.log(text);
    }
}

// --- Finding Claude Code and the project -------------------------------------------------------

fn claude_exe() -> Option<PathBuf> {
    let name = if cfg!(windows) { "claude.exe" } else { "claude" };
    let mut dirs: Vec<PathBuf> = std::env::var_os("PATH").map(|p| std::env::split_paths(&p).collect()).unwrap_or_default();
    if let Some(home) = dirs::home_dir() {
        dirs.push(home.join(".local").join("bin"));
        dirs.push(home.join(".claude").join("local"));
        if let Some(appdata) = dirs::data_dir() {
            dirs.push(appdata.join("npm"));
        }
        dirs.push(home.join(".npm-global").join("bin"));
    }
    dirs.push(PathBuf::from("/opt/homebrew/bin"));
    dirs.push(PathBuf::from("/usr/local/bin"));
    let mut found = dirs.into_iter().map(|d| d.join(name)).find(|p| p.is_file());
    // npm's launcher on Windows is claude.cmd.
    if found.is_none() && cfg!(windows) {
        found = dirs::data_dir().map(|d| d.join("npm").join("claude.cmd")).filter(|p| p.is_file());
    }
    found
}

/// The folders Claude Code has been used in, from its own settings (~/.claude.json).
fn known_projects() -> Vec<PathBuf> {
    let Some(home) = dirs::home_dir() else { return vec![] };
    let Ok(text) = std::fs::read_to_string(home.join(".claude.json")) else { return vec![] };
    let Ok(v) = serde_json::from_str::<Value>(&text) else { return vec![] };
    let mut out: Vec<PathBuf> = v["projects"]
        .as_object()
        .map(|o| o.keys().map(PathBuf::from).filter(|p| p.is_dir()).collect())
        .unwrap_or_default();
    // Not Panoram's own scratch folders or temporary ones.
    out.retain(|p| {
        let s = p.to_string_lossy().to_lowercase();
        !s.contains("\\temp\\") && !s.contains("/tmp/") && !s.contains("appdata\\local\\temp")
    });
    out
}

fn project_name(p: &Path) -> String {
    p.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_else(|| p.to_string_lossy().to_string())
}

fn resolve_folder(asked: Option<&str>) -> Result<PathBuf> {
    let asked = asked.map(str::trim).filter(|s| !s.is_empty());
    let Some(name) = asked else {
        return memory()
            .last
            .map(PathBuf::from)
            .filter(|p| p.is_dir())
            .ok_or_else(|| anyhow!("no project folder yet: ask the user which project ({})", names_hint()));
    };
    let as_path = PathBuf::from(name);
    if as_path.is_absolute() && as_path.is_dir() {
        return Ok(as_path);
    }
    let want = name.to_lowercase();
    let projects = known_projects();
    let exact: Vec<&PathBuf> = projects.iter().filter(|p| project_name(p).to_lowercase() == want).collect();
    let pick = if exact.is_empty() {
        projects.iter().filter(|p| project_name(p).to_lowercase().contains(&want)).collect::<Vec<_>>()
    } else {
        exact
    };
    match pick.as_slice() {
        [one] => Ok((*one).clone()),
        [] => bail!("no Claude Code project called {name}: ask the user for the folder ({})", names_hint()),
        many => bail!(
            "several projects match {name}: {}; ask the user which",
            many.iter().map(|p| p.to_string_lossy().to_string()).collect::<Vec<_>>().join(", ")
        ),
    }
}

fn names_hint() -> String {
    let names: Vec<String> = known_projects().iter().map(|p| project_name(p)).take(15).collect();
    if names.is_empty() {
        "Claude Code hasn't been used in any folder yet".into()
    } else {
        format!("known projects: {}", names.join(", "))
    }
}

/// The conversation to continue in each folder, and the folder used last. Kept on disk so a
/// follow-up works after Panoram restarts.
#[derive(serde::Serialize, serde::Deserialize, Default)]
struct Memory {
    last: Option<String>,
    sessions: HashMap<String, String>,
}

fn memory_path() -> PathBuf {
    crate::config::app_dir().join("claude-code").join("sessions.json")
}

fn memory() -> Memory {
    std::fs::read_to_string(memory_path()).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default()
}

fn remember(folder: &Path, session: Option<&str>) {
    let mut m = memory();
    let key = folder.to_string_lossy().to_string();
    m.last = Some(key.clone());
    if let Some(s) = session {
        m.sessions.insert(key, s.to_string());
    }
    if let Some(dir) = memory_path().parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    if let Ok(text) = serde_json::to_string_pretty(&m) {
        let _ = std::fs::write(memory_path(), text);
    }
}

// --- Asking the user (the gate) ----------------------------------------------------------------

/// Where the hook reaches this Panoram: a local port and a secret, made once per run.
fn gate() -> Result<&'static (u16, String)> {
    static GATE: OnceLock<(u16, String)> = OnceLock::new();
    if let Some(g) = GATE.get() {
        return Ok(g);
    }
    let listener = std::net::TcpListener::bind(("127.0.0.1", 0)).context("couldn't open Panoram's local approval port")?;
    let port = listener.local_addr()?.port();
    let secret = uuid::Uuid::new_v4().simple().to_string();
    let s = secret.clone();
    std::thread::Builder::new().name("claude-code-gate".into()).spawn(move || {
        for conn in listener.incoming().flatten() {
            let s = s.clone();
            std::thread::spawn(move || {
                let _ = serve(conn, &s);
            });
        }
    })?;
    Ok(GATE.get_or_init(|| (port, secret)))
}

/// One question from the hook: asks the user, waits, and answers "allow" or "deny".
fn serve(conn: std::net::TcpStream, secret: &str) -> Result<()> {
    let mut reader = BufReader::new(conn.try_clone()?);
    let mut line = String::new();
    reader.read_line(&mut line)?;
    let q: Value = serde_json::from_str(&line)?;
    if q["secret"].as_str() != Some(secret) {
        return Ok(());
    }
    let why = q["why"].as_str().unwrap_or("do something destructive").to_string();
    let detail = q["detail"].as_str().unwrap_or_default().to_string();
    let id = NEXT_ASK.fetch_add(1, Ordering::Relaxed);
    let first = {
        let mut asks = ASKS.lock().unwrap_or_else(|e| e.into_inner());
        asks.push(Ask { id, why: why.clone(), detail: detail.clone(), task: TASK.load(Ordering::Relaxed), answer: None });
        asks.len() == 1
    };
    log(format!("Claude Code wants to {why}: {detail}"));
    if first {
        ask(&question(&why, &detail));
    }
    status("Claude Code is waiting for your yes".into());

    let started = Instant::now();
    let mut asks = ASKS.lock().unwrap_or_else(|e| e.into_inner());
    let allow = loop {
        if let Some(a) = asks.iter().find(|a| a.id == id).and_then(|a| a.answer) {
            break a;
        }
        let left = ASK_TIMEOUT.saturating_sub(started.elapsed());
        if left.is_zero() {
            break false;
        }
        asks = ANSWERED.wait_timeout(asks, left).unwrap_or_else(|e| e.into_inner()).0;
    };
    asks.retain(|a| a.id != id);
    // The next question, if Claude Code asked several at once.
    let next = asks.first().map(|a| question(&a.why, &a.detail));
    drop(asks);
    if let Some(q) = next {
        ask(&q);
    }
    let mut conn = conn;
    writeln!(conn, "{}", if allow { "allow" } else { "deny" })?;
    Ok(())
}

fn question(why: &str, detail: &str) -> String {
    let detail: String = detail.chars().take(140).collect();
    if detail.is_empty() {
        format!("Claude Code wants to {why}. Should it?")
    } else {
        format!("Claude Code wants to {why}: {detail}. Should it?")
    }
}

/// `Panoram --claude-code-hook`: Claude Code's PreToolUse hook. Reads the tool call on stdin and
/// prints the decision. Ordinary work is allowed at once; anything else waits for the user's
/// answer through the Panoram that started Claude Code.
pub fn hook_main() {
    let mut text = String::new();
    let _ = std::io::Read::read_to_string(&mut std::io::stdin(), &mut text);
    let call: Value = serde_json::from_str(&text).unwrap_or_default();
    let tool = call["tool_name"].as_str().unwrap_or_default();
    let input = &call["tool_input"];
    let decision = match guard::needs_yes(tool, input) {
        None => ("allow", String::new()),
        Some(why) => match ask_panoram(&why, &detail(tool, input)) {
            Ok(true) => ("allow", "The user agreed.".to_string()),
            Ok(false) => ("deny", format!("The user said no to this ({why}). Don't try it another way; carry on without it or stop.")),
            Err(e) => ("deny", format!("Panoram couldn't ask the user ({e}), so this wasn't done.")),
        },
    };
    let mut out = json!({ "hookSpecificOutput": { "hookEventName": "PreToolUse", "permissionDecision": decision.0 } });
    if !decision.1.is_empty() {
        out["hookSpecificOutput"]["permissionDecisionReason"] = decision.1.into();
    }
    println!("{out}");
}

fn ask_panoram(why: &str, detail: &str) -> Result<bool> {
    let gate = std::env::var("PANORAM_GATE").map_err(|_| anyhow!("not started by Panoram"))?;
    let (port, secret) = gate.split_once(' ').ok_or_else(|| anyhow!("bad PANORAM_GATE"))?;
    let mut conn = std::net::TcpStream::connect(("127.0.0.1", port.parse::<u16>()?))?;
    writeln!(conn, "{}", json!({ "secret": secret, "why": why, "detail": detail }))?;
    let mut answer = String::new();
    BufReader::new(conn).read_line(&mut answer)?;
    Ok(answer.trim() == "allow")
}

/// The part of a tool call the user needs to hear to decide.
fn detail(tool: &str, input: &Value) -> String {
    let s = input["command"]
        .as_str()
        .or_else(|| input["file_path"].as_str())
        .or_else(|| input["notebook_path"].as_str())
        .map(str::to_string)
        .unwrap_or_else(|| if input.is_object() && input.as_object().is_some_and(|o| !o.is_empty()) { format!("{tool} {input}") } else { tool.to_string() });
    s.split_whitespace().collect::<Vec<_>>().join(" ").chars().take(300).collect()
}

// --- Running it --------------------------------------------------------------------------------

/// Claude Code's settings for runs Panoram starts: the API key helper and the hook.
fn settings_file() -> Result<PathBuf> {
    let exe = std::env::current_exe()?;
    let helper = if cfg!(windows) { "cmd /c echo %PANORAM_CC_KEY%" } else { "printenv PANORAM_CC_KEY" };
    let settings = json!({
        "apiKeyHelper": helper,
        "hooks": { "PreToolUse": [{ "matcher": "*", "hooks": [{
            "type": "command",
            "command": format!("\"{}\" --claude-code-hook", exe.display()),
            // Long enough for the user to hear the question and answer it.
            "timeout": ASK_TIMEOUT.as_secs() + 60,
        }] }] }
    });
    let path = crate::config::app_dir().join("claude-code").join("settings.json");
    std::fs::create_dir_all(path.parent().unwrap())?;
    std::fs::write(&path, serde_json::to_string_pretty(&settings)?)?;
    Ok(path)
}

fn anthropic_key() -> Option<String> {
    let cfg = crate::config::Config::load();
    cfg.keys.get(&crate::config::Provider::Anthropic).map(|k| k.trim().to_string()).filter(|k| !k.is_empty())
}

fn start(input: &Value, ui: &UiHandle, speak: &Sender<String>) -> Result<String> {
    // Safeguard: Claude Code never starts before the terms are agreed (agreement.rs).
    crate::agreement::require()?;
    let request = input["request"].as_str().unwrap_or_default().trim().to_string();
    if request.is_empty() {
        bail!("say what Claude Code should do in request");
    }
    if RUNNING.lock().map(|r| r.is_some()).unwrap_or(false) {
        let r = RUNNING.lock().unwrap();
        let r = r.as_ref().unwrap();
        bail!(
            "Claude Code is still working in {} on \"{}\". Tell the user; it can be stopped with claude_code_stop.",
            project_name(&r.folder),
            r.request
        );
    }
    let exe = claude_exe().ok_or_else(|| anyhow!("Claude Code isn't installed on this computer (no claude command found). Tell the user it's at claude.com/code."))?;
    let key = anthropic_key().ok_or_else(|| {
        anyhow!(
            "Claude Code needs an Anthropic API key in Panoram (AI service: Anthropic). Anthropic's terms don't let other apps use a Claude subscription, so Panoram runs Claude Code on the user's API key. Tell the user."
        )
    })?;
    let folder = resolve_folder(input["folder"].as_str())?;
    let fresh = input["new_conversation"].as_bool().unwrap_or(false);
    let resume = if fresh { None } else { memory().sessions.get(&folder.to_string_lossy().to_string()).cloned() };
    let (port, secret) = gate()?;

    let mut cmd = Command::new(&exe);
    cmd.arg("-p")
        .arg(&request)
        .args(["--output-format", "stream-json", "--verbose", "--settings"])
        .arg(settings_file()?)
        .current_dir(&folder)
        .env("PANORAM_CC_KEY", &key)
        .env("PANORAM_GATE", format!("{port} {secret}"))
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    if let Some(id) = &resume {
        cmd.args(["--resume", id]);
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
    }
    let mut child = cmd.spawn().with_context(|| format!("couldn't start {}", exe.display()))?;
    let stdout = child.stdout.take().unwrap();
    let stderr = child.stderr.take().unwrap();
    let child = Arc::new(Mutex::new(child));

    if let Ok(mut v) = VOICE.lock() {
        *v = Some((ui.clone(), speak.clone()));
    }
    remember(&folder, None);
    let name = project_name(&folder);
    ui.log(format!("Claude Code in {name}: {request}"));
    ui.status(format!("Claude Code is working in {name}"));
    *RUNNING.lock().unwrap() = Some(Running {
        folder: folder.clone(),
        request: request.clone(),
        started: Instant::now(),
        now: "starting".into(),
        child,
    });

    // The last lines of errors, for when it stops without an answer.
    let errors: Arc<Mutex<Vec<String>>> = Arc::default();
    let errs = errors.clone();
    std::thread::spawn(move || {
        for line in BufReader::new(stderr).lines().map_while(Result::ok) {
            let mut e = errs.lock().unwrap();
            e.push(line);
            let n = e.len();
            if n > 20 {
                e.drain(..n - 20);
            }
        }
    });
    let req = request.clone();
    std::thread::Builder::new().name("claude-code".into()).spawn(move || follow(stdout, folder, req, errors))?;

    Ok(format!(
        "Claude Code started in {name}{}. It works in the background; Panoram tells the user when it's done or needs a yes. Finish now with one short sentence.",
        if resume.is_some() { ", continuing the last conversation there" } else { "" }
    ))
}

/// Reads Claude Code's progress until it finishes.
fn follow(stdout: std::process::ChildStdout, folder: PathBuf, request: String, errors: Arc<Mutex<Vec<String>>>) {
    let mut session: Option<String> = None;
    let mut result: Option<(String, bool)> = None;
    let mut last_text = String::new();
    for line in BufReader::new(stdout).lines().map_while(Result::ok) {
        let Ok(e) = serde_json::from_str::<Value>(&line) else { continue };
        if let Some(id) = e["session_id"].as_str() {
            if session.as_deref() != Some(id) {
                session = Some(id.to_string());
                remember(&folder, session.as_deref());
            }
        }
        match e["type"].as_str() {
            Some("assistant") => {
                for c in e["message"]["content"].as_array().into_iter().flatten() {
                    match c["type"].as_str() {
                        Some("tool_use") => {
                            let doing = doing(c["name"].as_str().unwrap_or_default(), &c["input"]);
                            log(format!("Claude Code: {doing}"));
                            status(format!("Claude Code: {doing}"));
                            if let Ok(mut r) = RUNNING.lock() {
                                if let Some(r) = r.as_mut() {
                                    r.now = doing;
                                }
                            }
                        }
                        Some("text") => last_text = c["text"].as_str().unwrap_or_default().to_string(),
                        _ => {}
                    }
                }
            }
            Some("result") => {
                let text = e["result"].as_str().map(str::to_string).unwrap_or_else(|| last_text.clone());
                let failed = e["is_error"].as_bool().unwrap_or(false) || e["subtype"].as_str().is_some_and(|s| s != "success");
                if let Some(cost) = e["total_cost_usd"].as_f64() {
                    log(format!("Claude Code cost about ${cost:.2} on your Anthropic API key"));
                }
                result = Some((text, failed));
            }
            _ => {}
        }
    }
    // Wait for the process, and forget it.
    let stopped_by_user = RUNNING.lock().ok().and_then(|mut r| r.take()).map(|r| {
        let _ = r.child.lock().map(|mut c| c.wait());
        r.now == "stopping"
    });
    // Any question still waiting is moot now.
    if let Ok(mut asks) = ASKS.lock() {
        asks.clear();
    }
    let name = project_name(&folder);
    let (text, spoken) = match result {
        _ if stopped_by_user == Some(true) => ("Stopped.".to_string(), format!("Claude Code stopped working in {name}.")),
        Some((text, false)) => {
            let spoken = format!("Claude Code is done in {name}: {}", first_sentences(&text, 220));
            (text, spoken)
        }
        Some((text, true)) => (text.clone(), format!("Claude Code ran into a problem in {name}: {}", first_sentences(&text, 200))),
        None => {
            let tail = errors.lock().map(|e| e.join("\n")).unwrap_or_default();
            let why = first_sentences(tail.lines().rev().find(|l| !l.trim().is_empty()).unwrap_or("it stopped without an answer"), 200);
            (tail, format!("Claude Code stopped in {name}: {why}"))
        }
    };
    if let Ok(mut l) = LAST.lock() {
        *l = Some(Finished { folder: folder.clone(), request, result: text.clone(), at: chrono::Local::now() });
    }
    // The full answer goes in the chat; the voice reads the start of it.
    if let Some((ui, speak)) = VOICE.lock().ok().and_then(|v| v.clone()) {
        if !text.is_empty() && text != "Stopped." {
            ui.assistant(format!("Claude Code ({name}):\n{text}"));
        }
        ui.caption(spoken.clone());
        ui.status("Listening");
        let _ = speak.send(spoken);
    }
}

/// What a tool call is doing, in a few words.
fn doing(tool: &str, input: &Value) -> String {
    // The last part of the path, with either separator: on Linux and macOS a Windows path's
    // backslashes aren't separators to Path.
    let file = |k: &str| {
        input[k]
            .as_str()
            .map(|p| p.trim_end_matches(['/', '\\']).rsplit(['/', '\\']).next().unwrap_or(p).to_string())
            .unwrap_or_default()
    };
    let cmd = || input["command"].as_str().unwrap_or_default().split_whitespace().collect::<Vec<_>>().join(" ").chars().take(70).collect::<String>();
    match tool {
        "Read" => format!("reading {}", file("file_path")),
        "Edit" | "MultiEdit" => format!("editing {}", file("file_path")),
        "Write" => format!("writing {}", file("file_path")),
        "Bash" | "PowerShell" => format!("running {}", cmd()),
        "Grep" | "Glob" => "searching the code".into(),
        "WebSearch" | "WebFetch" => "looking something up".into(),
        "TodoWrite" => "planning".into(),
        "Task" | "Agent" => "starting a helper".into(),
        t => format!("using {t}"),
    }
}

/// The first sentences of `text`, up to about `max` characters, without markdown.
fn first_sentences(text: &str, max: usize) -> String {
    let plain: String = text
        .lines()
        .map(|l| l.trim().trim_start_matches(['#', '-', '*', '>', ' ']).trim())
        .filter(|l| !l.is_empty() && !l.starts_with("```"))
        .collect::<Vec<_>>()
        .join(" ")
        .replace("**", "")
        .replace('`', "");
    if plain.chars().count() <= max {
        return plain;
    }
    let cut: String = plain.chars().take(max).collect();
    match cut.rfind(['.', '!', '?']) {
        Some(i) if i > max / 3 => cut[..=i].to_string(),
        _ => format!("{}…", cut.trim_end()),
    }
}

fn stop() -> Result<String> {
    let child = {
        let mut r = RUNNING.lock().unwrap();
        let Some(r) = r.as_mut() else { bail!("Claude Code isn't working on anything") };
        r.now = "stopping".into();
        r.child.clone()
    };
    // A waiting question is answered no, so the hook lets go.
    if let Ok(mut asks) = ASKS.lock() {
        for a in asks.iter_mut() {
            a.answer = Some(false);
        }
    }
    ANSWERED.notify_all();
    let mut c = child.lock().unwrap();
    #[cfg(windows)]
    {
        // The whole tree: Claude Code starts shells and tools of its own.
        use std::os::windows::process::CommandExt;
        let _ = Command::new("taskkill").args(["/T", "/F", "/PID", &c.id().to_string()]).creation_flags(0x0800_0000).status();
    }
    let _ = c.kill();
    Ok("Stopping Claude Code.".into())
}

fn answer(input: &Value) -> Result<String> {
    let allow = input["allow"].as_bool().ok_or_else(|| anyhow!("give allow true or false"))?;
    let now = TASK.load(Ordering::Relaxed);
    let mut asks = ASKS.lock().unwrap();
    let Some(a) = asks.iter_mut().find(|a| a.answer.is_none()) else { bail!("Claude Code isn't waiting for an answer") };
    if a.task >= now {
        bail!("the user hasn't answered yet: ask them, and finish; answer only in their next request");
    }
    a.answer = Some(allow);
    let what = a.why.clone();
    drop(asks);
    ANSWERED.notify_all();
    log(format!("You {} Claude Code to {what}", if allow { "allowed" } else { "didn't allow" }));
    Ok(if allow {
        format!("Told Claude Code yes: it can {what}. Finish with a short reply.")
    } else {
        format!("Told Claude Code no: it won't {what}. Finish with a short reply.")
    })
}

/// Runs one of the tools. `ui` and `speak` let a background run speak up later.
pub fn run_tool(name: &str, input: &Value, ui: &UiHandle, speak: &Sender<String>) -> Result<String> {
    match name {
        "claude_code" => start(input, ui, speak),
        "claude_code_answer" => answer(input),
        "claude_code_stop" => stop(),
        _ => bail!("unknown tool {name}"),
    }
}

/// For the AI's request text: what Claude Code is doing, what it's waiting for, what it last
/// finished, and the projects it knows.
pub fn state_note() -> Option<String> {
    let mut parts = Vec::new();
    if let Some(a) = ASKS.lock().ok().and_then(|a| a.iter().find(|a| a.answer.is_none()).map(|a| (a.why.clone(), a.detail.clone()))) {
        parts.push(format!(
            "Claude Code is waiting for the user's yes to {}: {}. If this request answers that (in any words), call claude_code_answer; otherwise remind them it's waiting.",
            a.0, a.1
        ));
    }
    if let Some(r) = RUNNING.lock().ok().and_then(|r| r.as_ref().map(|r| (project_name(&r.folder), r.request.clone(), r.started.elapsed(), r.now.clone()))) {
        parts.push(format!("Claude Code is working in {} on \"{}\" ({} min so far; now {}).", r.0, r.1, r.2.as_secs() / 60, r.3));
    }
    if let Some(l) = LAST.lock().ok().and_then(|l| l.as_ref().map(|l| (project_name(&l.folder), l.request.clone(), l.result.clone(), l.at))) {
        let result: String = l.2.chars().take(700).collect();
        parts.push(format!("Claude Code last finished at {} in {} (\"{}\"): {}", l.3.format("%H:%M"), l.0, l.1, result));
    }
    let names: Vec<String> = known_projects().iter().map(|p| project_name(p)).take(15).collect();
    if !names.is_empty() {
        parts.push(format!("Projects Claude Code knows: {}.", names.join(", ")));
    }
    if parts.is_empty() {
        None
    } else {
        Some(parts.join(" "))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn speaks_the_start_of_an_answer() {
        let text = "## Done\n\nI fixed the **login bug** in `auth.rs`. The tests pass.\n\n- one\n- two";
        assert_eq!(first_sentences(text, 200), "Done I fixed the login bug in auth.rs. The tests pass. one two");
        assert_eq!(first_sentences("First sentence here. Second one is much longer than the limit allows.", 40), "First sentence here.");
    }

    /// The hook's question reaches Panoram, can't be answered in the request that's running, and
    /// is answered by the next one.
    #[test]
    fn asks_and_waits_for_the_next_request() {
        let (port, secret) = gate().unwrap().clone();
        std::env::set_var("PANORAM_GATE", format!("{port} {secret}"));
        let asked = std::thread::spawn(|| ask_panoram("delete files", "rm -rf build"));
        while ASKS.lock().unwrap().is_empty() {
            std::thread::sleep(Duration::from_millis(10));
        }
        assert!(state_note().unwrap().contains("waiting for the user's yes to delete files: rm -rf build"));
        // Same request as the question: refused.
        assert!(answer(&json!({ "allow": true })).is_err());
        new_task();
        answer(&json!({ "allow": true })).unwrap();
        assert!(asked.join().unwrap().unwrap());
        assert!(ASKS.lock().unwrap().is_empty());
        // A wrong secret gets no answer at all.
        std::env::set_var("PANORAM_GATE", format!("{port} wrong"));
        assert!(ask_panoram("delete files", "x").map(|a| !a).unwrap_or(true));
    }

    #[test]
    fn says_what_it_is_doing() {
        assert_eq!(doing("Edit", &json!({ "file_path": "C:\\code\\src\\main.rs" })), "editing main.rs");
        assert_eq!(doing("Bash", &json!({ "command": "cargo   test" })), "running cargo test");
    }
}

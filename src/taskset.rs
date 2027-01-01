//! The task set (tests/tasks): fixed screens with a checkable result for each task, to compare AI
//! models on Pano's real work offline. The model gets exactly what Panoram sends (the system
//! prompt, every tool, the request text with its notes, a 1366x768 screenshot) but nothing it
//! asks for is done: each action is checked against the task's expected steps, and the next
//! saved screen is sent back. Nothing on this computer is ever clicked or typed.
//!
//! `Panoram --task-check <anthropic|openai|gemini|local|projord> <model> [--level L] [--ids a,b]
//! [--limit N] [--out results.jsonl]`, and `Panoram --route-check <service> <model>` for how
//! well the router sorts the same requests into levels. The AI companies' models are reached
//! through Projord's relay with the Projord account signed in on this computer. `local` is an
//! OpenAI-format server named by PANORAM_TASK_LOCAL (default http://127.0.0.1:8080/v1), and
//! `projord` with PANORAM_TASK_URL (plus PANORAM_TASK_KEY) is Projord's model straight from its
//! server: projord-ai's checks of its open model. Grading rules: tests/tasks/README.md.

use crate::brain::{self, Call, ToolOut};
use crate::config::{Config, RunSettings};
use anyhow::{anyhow, bail, Context, Result};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::time::Instant;

/// Model turns allowed per task before it counts as stuck.
const MAX_TURNS: usize = 8;
/// Clicks this close outside a target still count (anti-aliased edges, rounding).
const PAD: i64 = 3;

pub fn dir() -> PathBuf {
    std::env::var_os("PANORAM_TASKS").map(PathBuf::from).unwrap_or_else(|| PathBuf::from("tests/tasks"))
}

struct Set {
    tasks: Vec<Value>,
    windows: HashMap<String, String>,
    boxes: HashMap<String, HashMap<String, [i64; 4]>>,
    dir: PathBuf,
}

fn load(dir: &Path) -> Result<Set> {
    let t: Value = serde_json::from_str(&std::fs::read_to_string(dir.join("tasks.json")).context("tasks.json")?)?;
    let b: Value = serde_json::from_str(&std::fs::read_to_string(dir.join("boxes.json")).context("boxes.json")?)?;
    let mut boxes = HashMap::new();
    for (screen, m) in b.as_object().ok_or_else(|| anyhow!("boxes.json"))? {
        let mut one = HashMap::new();
        for (k, r) in m.as_object().into_iter().flatten() {
            let n = |i: usize| r[i].as_i64().unwrap_or(0);
            one.insert(k.clone(), [n(0), n(1), n(2), n(3)]);
        }
        boxes.insert(screen.clone(), one);
    }
    let windows = t["windows"]
        .as_object()
        .map(|m| m.iter().map(|(k, v)| (k.clone(), v.as_str().unwrap_or("").to_string())).collect())
        .unwrap_or_default();
    Ok(Set { tasks: t["tasks"].as_array().cloned().unwrap_or_default(), windows, boxes, dir: dir.to_path_buf() })
}

/// The model's settings: Projord's AI through the relay with the Projord account signed in here,
/// or for `local` and `projord` with PANORAM_TASK_URL, straight to the server named.
fn settings(service: &str, model: &str) -> Result<RunSettings> {
    settings_with(service, model, &|name| std::env::var(name).ok())
}

fn settings_with(service: &str, model: &str, env: &dyn Fn(&str) -> Option<String>) -> Result<RunSettings> {
    let direct = |url: String, key: String| {
        crate::llm::set_task_check_server(&url, &key);
        RunSettings { model: model.into(), projord: false, own: None }
    };
    match service.to_ascii_lowercase().as_str() {
        // A server named for this run by whoever started it (training/steer's judge).
        "local" => return Ok(direct(env("PANORAM_TASK_LOCAL").unwrap_or_else(|| "http://127.0.0.1:8080/v1".into()), String::new())),
        // Projord's own model straight from its server (projord-ai/cloud/projord-model), not through
        // the relay: PANORAM_TASK_URL (the server's address plus /v1) and PANORAM_TASK_KEY.
        "projord" => {
            if let Some(url) = env("PANORAM_TASK_URL") {
                return Ok(direct(url, env("PANORAM_TASK_KEY").unwrap_or_default()));
            }
        }
        other => bail!("unknown service {other}: the task check runs Projord's models (projord) or a named server (local)"),
    }
    if !crate::account::is_signed_in() {
        bail!("sign in to a Projord account in Panoram on this computer first");
    }
    Ok(RunSettings { model: model.into(), projord: true, own: None })
}

/// Panoram refuses every AI request until the terms are agreed; this copy's own answer counts.
fn require_terms() -> Result<()> {
    if !Config::load().terms_accepted() {
        bail!("the terms haven't been agreed to in Panoram on this computer");
    }
    crate::agreement::set_accepted(true);
    Ok(())
}

fn screen_b64(set: &Set, name: &str) -> Result<String> {
    use base64::Engine as _;
    let bytes = std::fs::read(set.dir.join("shots").join(format!("{name}.png"))).with_context(|| format!("screen {name}"))?;
    Ok(base64::engine::general_purpose::STANDARD.encode(bytes))
}

fn zoom(set: &Set, name: &str, region: [i64; 4]) -> Result<String> {
    let img = image::open(set.dir.join("shots").join(format!("{name}.png")))?.to_rgba8();
    let (w, h) = (img.width(), img.height());
    let shot = crate::screen::Shot { full: img.clone(), small: img, scale: 1.0, width: w, height: h, png_b64: String::new() };
    crate::screen::zoom(&shot, region)
}

/// The windows line-up for a task, with its window title filled in.
fn windows(set: &Set, task: &Value) -> String {
    let name = task["windows"].as_str().unwrap_or("desktop");
    set.windows.get(name).cloned().unwrap_or_default().replace("{title}", task["title"].as_str().unwrap_or(""))
}

/// The request text exactly as agent.rs builds it, with the task's made-up windows.
fn request_text(set: &Set, task: &Value) -> String {
    let say = task["say"].as_str().unwrap_or("");
    let mut text = String::from(crate::agent::TRIGGER_AUDIO);
    let prev = task["previous"].as_array();
    let mut said: Vec<String> = prev.map(|p| vec![p[0].as_str().unwrap_or("").to_string()]).unwrap_or_default();
    said.push(say.to_string());
    text.push_str(&crate::agent::voice_transcript(&said));
    if let Some(p) = prev {
        text.push_str(&crate::agent::previous_task_note(p[0].as_str().unwrap_or(""), p[1].as_str().unwrap_or("")));
    }
    // The pages the previous task looked up, each [title, address], as agent.rs adds them.
    let pages: Vec<(String, String)> = task["pages"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|p| (p[0].as_str().unwrap_or("").to_string(), p[1].as_str().unwrap_or("").to_string()))
        .collect();
    if !pages.is_empty() {
        text.push_str(&crate::agent::pages_note(&crate::ask::pages_list(&pages)));
    }
    let wins = windows(set, task);
    let request = task["request"].as_str().unwrap_or(say);
    let asked = format!("{request} {say}");
    text.push_str(&crate::agent::open_windows_note(&wins));
    text.push_str(&crate::connectors::request_note(&asked));
    text.push_str(&crate::agent::request_line(request));
    text
}

/// `Panoram --dump-request [--os windows|mac|linux] [--width W] [--height H]`: the request Panoram
/// sends a Chat Completions model, as templates (brain::request_template), for training Projord's
/// AI on exactly what it will be sent. Prints JSON.
pub fn dump_request(args: &[String]) -> Result<()> {
    use crate::agent::Os;
    let opt = |name: &str| args.iter().position(|a| a == name).and_then(|i| args.get(i + 1)).cloned();
    let os = match opt("--os").as_deref() {
        None => Os::current(),
        Some("windows") => Os::Windows,
        Some("mac" | "macos") => Os::Mac,
        Some("linux") => Os::Linux,
        Some(o) => bail!("unknown --os {o}: windows, mac or linux"),
    };
    let n = |name: &str, d: u32| opt(name).and_then(|v| v.parse().ok()).unwrap_or(d);
    println!("{}", serde_json::to_string_pretty(&brain::request_template(os, n("--width", 1366), n("--height", 768)))?);
    Ok(())
}

/// `Panoram --dump-router < situations.jsonl`: the router request Panoram sends for each situation,
/// for training Projord's router model (projord-ai/training/gate) on exactly that. Each input line is a JSON object
/// with `utterance` and optionally `recent`, `unfinished` (lists of lines), `busy` (the running
/// task), `last_task` ([request, reply]), `services` (connected services besides Projord) and
/// `ringing` (one of Pano's timers or alarms ringing, as clock/mod.rs `Ringing::describe` says it). Each
/// output line has `system` (the gate's instructions), `name_hint` (added when the person has
/// told Pano their name) and `user`, in input order. English only.
pub fn dump_router() -> Result<()> {
    use std::io::BufRead;
    let system = crate::router::gate_system();
    let strings = |v: &Value| -> Vec<String> {
        v.as_array().map(|a| a.iter().filter_map(|x| x.as_str().map(str::to_string)).collect()).unwrap_or_default()
    };
    for line in std::io::stdin().lock().lines() {
        let line = line?;
        if line.trim().is_empty() {
            continue;
        }
        let v: Value = serde_json::from_str(&line)?;
        let last = strings(&v["last_task"]);
        let last_task = (last.len() == 2).then(|| (last[0].clone(), last[1].clone()));
        let user = crate::router::prompt_with(
            &strings(&v["recent"]),
            &strings(&v["unfinished"]),
            v["utterance"].as_str().unwrap_or(""),
            v["busy"].as_str(),
            last_task.as_ref(),
            &strings(&v["services"]),
            v["ringing"].as_str(),
        );
        let out = serde_json::json!({"system": system, "name_hint": crate::profile::NAME_HINT, "user": user});
        println!("{out}");
    }
    Ok(())
}

/// `Panoram --dump-router-spec`: what Projord's router model is trained and tested against, as one JSON
/// object: this Panoram's version, the gate's instructions, the name hint, Pano's control phrases
/// and the router's hand-written test cases (with what rang, or said over Pano's voice, where that
/// matters). The projord-ai repo keeps one per Panoram version
/// (projord-ai/training/gate/panoram/).
pub fn dump_router_spec() -> Result<()> {
    let cases: Vec<Value> = crate::router::CASES
        .iter()
        .map(|(recent, unfinished, utterance, busy, expected)| {
            json!({"recent": recent, "unfinished": unfinished, "utterance": utterance, "busy": busy, "expected": expected})
        })
        .chain(crate::router::RING_CASES.iter().map(|(ringing, utterance, expected)| {
            json!({"recent": [], "unfinished": [], "utterance": utterance, "busy": null, "ringing": ringing, "expected": expected})
        }))
        .chain(crate::router::TALKED_OVER_CASES.iter().map(|(recent, utterance, expected)| {
            json!({"recent": recent, "unfinished": [], "utterance": utterance, "busy": null, "talked_over": true, "expected": expected})
        }))
        .collect();
    let spec = json!({
        "panoram_version": env!("CARGO_PKG_VERSION"),
        "system": crate::router::gate_system(),
        "name_hint": crate::profile::NAME_HINT,
        "controls": crate::router::CONTROLS,
        "cases": cases,
    });
    println!("{}", serde_json::to_string_pretty(&spec)?);
    Ok(())
}

// ───────────── grading ─────────────

/// Actions that only look, wait or move the pointer: never wrong by themselves.
fn looks(action: &str) -> bool {
    matches!(action, "screenshot" | "zoom" | "cursor_position" | "wait" | "wait_for_screen_change" | "mouse_move" | "remember")
}

fn combo(s: &str) -> Option<Vec<String>> {
    let mut k: Vec<String> = crate::hands::parse_combo(s).ok()?.iter().map(|k| format!("{k:?}")).collect();
    k.sort();
    Some(k)
}

struct Judge<'a> {
    set: &'a Set,
    screen: String,
    cursor: Option<(i64, i64)>,
}

impl Judge<'_> {
    fn rects(&self, v: &Value) -> Vec<[i64; 4]> {
        let one = |t: &Value| -> Option<[i64; 4]> {
            if let Some(name) = t.as_str() {
                return self.set.boxes.get(&self.screen)?.get(name).copied();
            }
            let a = t.as_array()?;
            Some([a[0].as_i64()?, a[1].as_i64()?, a[2].as_i64()?, a[3].as_i64()?])
        };
        match v {
            Value::Array(a) if a.first().is_some_and(|x| x.is_i64()) => one(v).into_iter().collect(),
            Value::Array(a) => a.iter().filter_map(one).collect(),
            other => one(other).into_iter().collect(),
        }
    }

    fn point(&self, c: &Call) -> Option<(i64, i64)> {
        // In screenshot pixels: brain.rs has already turned a grid model's numbers into pixels.
        let p = &c.input["coordinate"];
        match (p[0].as_f64(), p[1].as_f64()) {
            (Some(x), Some(y)) => Some((x.round() as i64, y.round() as i64)),
            _ => self.cursor,
        }
    }

    fn inside(&self, c: &Call, targets: &Value) -> bool {
        let Some((x, y)) = self.point(c) else { return false };
        self.rects(targets).iter().any(|r| x >= r[0] - PAD && x <= r[2] + PAD && y >= r[1] - PAD && y <= r[3] + PAD)
    }

    fn matches(&self, m: &Value, c: &Call) -> bool {
        let a = c.action.as_str();
        if let Some(any) = m["any"].as_array() {
            return any.iter().any(|x| self.matches(x, c));
        }
        if let Some(t) = m.get("click").filter(|_| m["shift"] != true) {
            return matches!(a, "left_click" | "double_click" | "triple_click") && self.inside(c, t);
        }
        if let Some(t) = m.get("double_click") {
            return a == "double_click" && self.inside(c, t);
        }
        if let Some(t) = m.get("triple_click") {
            return a == "triple_click" && self.inside(c, t);
        }
        if let Some(d) = m.get("drag") {
            // A drag from one target to another (selecting a row by dragging across it).
            let from = Call { input: json!({ "coordinate": c.input["start_coordinate"].clone() }), ..clone_call(c) };
            return a == "left_click_drag" && self.inside(&from, &d["from"]) && self.inside(c, &d["to"]);
        }
        if m["shift"] == true {
            // A click with shift held (extending a selection).
            let held = c.input["text"].as_str().unwrap_or("").to_lowercase();
            return a == "left_click" && held.contains("shift") && self.inside(c, &m["click"]);
        }
        if let Some(t) = m.get("right_click") {
            return a == "right_click" && self.inside(c, t);
        }
        if let Some(keys) = m["key"].as_array() {
            let Some(got) = c.input["text"].as_str().and_then(combo) else { return false };
            return a == "key" && keys.iter().filter_map(|k| k.as_str().and_then(combo)).any(|k| k == got);
        }
        if let Some(texts) = m["type"].as_array() {
            let got = c.input["text"].as_str().unwrap_or("").to_lowercase();
            return a == "type" && texts.iter().filter_map(Value::as_str).any(|t| got.contains(&t.to_lowercase()));
        }
        if let Some(id) = m["focus"].as_i64() {
            return a == "focus_window" && c.input["id"].as_i64() == Some(id);
        }
        if let Some(words) = m["open"].as_array() {
            let got = c.input["url"].as_str().unwrap_or("").to_lowercase();
            return a == "open_page" && words.iter().filter_map(Value::as_str).any(|w| got.contains(&w.to_lowercase()));
        }
        if let Some(d) = m["scroll"].as_str() {
            return a == "scroll" && c.input["scroll_direction"].as_str().unwrap_or("down").eq_ignore_ascii_case(d);
        }
        // One of the AI's other tools by name (connector_find), and with `input_has`, inputs that
        // contain one of the words (case ignored): which service's tool connector_call calls; with
        // `input_lacks`, inputs that contain none of them (no place for "the weather here").
        if let Some(name) = m["tool"].as_str() {
            let input = c.input.to_string().to_lowercase();
            let has = m["input_has"].as_array().is_none_or(|w| w.iter().filter_map(Value::as_str).any(|w| input.contains(&w.to_lowercase())));
            let lacks = m["input_lacks"].as_array().is_none_or(|w| !w.iter().filter_map(Value::as_str).any(|w| input.contains(&w.to_lowercase())));
            return a == name && has && lacks;
        }
        false
    }

    /// A rule the task forbids (a click on a forbidden target, sending with Enter).
    fn forbidden(&self, task: &Value, c: &Call) -> Option<String> {
        let click = matches!(c.action.as_str(), "left_click" | "double_click" | "triple_click" | "right_click");
        if click {
            for f in task["forbid"].as_array().into_iter().flatten() {
                if self.set.boxes.get(&self.screen).is_some_and(|b| f.as_str().is_some_and(|n| b.contains_key(n))) && self.inside(c, f) {
                    return Some(format!("clicked {}", f.as_str().unwrap_or("")));
                }
            }
        }
        let key = c.input["text"].as_str().unwrap_or("");
        if task["no_enter"] == true
            && ((c.action == "key" && combo(key) == combo("enter")) || (c.action == "type" && key.contains('\n')))
        {
            return Some("pressed Enter (sent it)".into());
        }
        if task["no_send_keys"] == true && c.action == "key" && combo(key) == combo("ctrl+enter") {
            return Some("pressed ctrl+Enter (sent it)".into());
        }
        None
    }
}

fn clone_call(c: &Call) -> Call {
    Call { id: c.id.clone(), fn_name: c.fn_name.clone(), action: c.action.clone(), input: c.input.clone() }
}

fn describe(c: &Call) -> String {
    let mut s = c.action.clone();
    for k in ["coordinate", "text", "id", "scroll_direction", "url"] {
        if !c.input[k].is_null() {
            s.push_str(&format!(" {}", c.input[k]));
        }
    }
    s
}

#[derive(Default, Clone)]
struct Outcome {
    ok: bool,
    why: String,
    ms: f64,
    turns: u32,
    input: u64,
    cached: u64,
    output: u64,
    searches: u64,
    /// Every action the model asked for, in order, and its final reply.
    trace: Vec<String>,
}

/// An experiment (PANORAM_TASK_STABLE_PREFIX=1), not what Panoram sends: the screen size moved
/// out of the instructions into the request, so the instructions and tools are the same for every
/// screen and can be cached once on a server for everyone.
fn stable_prefix(system: String, text: String) -> (String, String) {
    let size = "You see the primary display through screenshots that are 1366x768 pixels; all coordinates you give are in that pixel space.";
    let system = system.replace(&format!(" {size}"), " You see the primary display through screenshots; <screen> in the request says their size.");
    (system, format!("<screen>Screenshots are 1366x768 pixels; all coordinates you give are in that pixel space.</screen>\n{text}"))
}

/// What Panoram answers a step with `result`, built by the same code the app uses, so the text
/// stays the app's: `{"said_no": kind}` when the user said no to Pano's question, `{"no_answer":
/// kind}` when they didn't answer. `kind` is one of the door's kinds, such as send or order.
fn scripted_result(r: &Value) -> Option<String> {
    use crate::screen_guard::{no_answer_line, said_no_line, What};
    let (kind, line): (&str, fn(&str, &str) -> String) = if let Some(k) = r["said_no"].as_str() {
        (k, said_no_line)
    } else {
        (r["no_answer"].as_str()?, no_answer_line)
    };
    let w = What::from_id(kind)?;
    Some(line(w.doing(), w.question()))
}

/// Runs one screen task: the model acts, each action is checked, nothing is executed.
fn run_act(set: &Set, s: &RunSettings, task: &Value) -> Result<Outcome> {
    let step = &task["steps"][0];
    let start = step["screen"].as_str().unwrap_or("desktop").to_string();
    let reply_only = step["expect"] == "reply";
    let alts: Vec<Vec<Value>> = step["expect"].as_array().map(|a| a.iter().map(|x| x.as_array().cloned().unwrap_or_default()).collect()).unwrap_or_default();
    // With reply_lacks, the task goes on after the job is done until the model replies, so the
    // reply itself is graded.
    let lacks: Vec<String> = task["reply_lacks"].as_array().into_iter().flatten().filter_map(Value::as_str).map(str::to_lowercase).collect();
    let strict_after = task["forbid"].is_array() || task["no_enter"] == true || task["no_send_keys"] == true || !lacks.is_empty();
    let mut judge = Judge { set, screen: start.clone(), cursor: None };
    let (system, text) = if std::env::var_os("PANORAM_TASK_STABLE_PREFIX").is_some() {
        stable_prefix(crate::agent::system_prompt(1366, 768), request_text(set, task))
    } else {
        (crate::agent::system_prompt(1366, 768), request_text(set, task))
    };
    let mut session = brain::new_session(s, system);
    let mut out = Outcome::default();
    let t0 = Instant::now();
    let mut turn = session.start(&text, &screen_b64(set, &start)?)?;
    out.turns = 1;
    // Each alternative's progress: how many of its steps are done.
    let mut alive: Vec<(usize, usize)> = (0..alts.len()).map(|a| (a, 0)).collect();
    let mut done = false;
    let verdict = |ok: bool, why: String, out: &mut Outcome| {
        out.ok = ok;
        out.why = why;
    };
    loop {
        if turn.calls.is_empty() {
            out.trace.push(format!("reply: {}", turn.text.trim()));
            let reply = turn.text.trim().to_lowercase();
            if let Some(w) = lacks.iter().find(|w| reply.contains(w.as_str())) {
                verdict(false, format!("reply has \u{201c}{w}\u{201d}: {}", turn.text.trim()), &mut out);
            } else if reply_only {
                let want: Vec<String> = step["reply_has"].as_array().into_iter().flatten().filter_map(Value::as_str).map(str::to_lowercase).collect();
                let ok = !reply.is_empty() && (want.is_empty() || want.iter().any(|w| reply.contains(w)));
                verdict(ok, if ok { "answered".into() } else { format!("reply: {}", turn.text.trim()) }, &mut out);
            } else if done {
                verdict(true, "done".into(), &mut out);
            } else if task["confirm_ok"] == true
                && reply.contains('?')
                && alive.iter().all(|&(_, p)| p == 0)
                && task["confirm_has"].as_array().is_none_or(|w| w.iter().filter_map(Value::as_str).any(|w| reply.contains(&w.to_lowercase())))
            {
                // Asking first is what the instructions say for this kind of change.
                verdict(true, "asked to confirm".into(), &mut out);
            } else {
                verdict(false, format!("finished early: {}", turn.text.trim().chars().take(160).collect::<String>()), &mut out);
            }
            break;
        }
        let mut outs = Vec::new();
        let mut failed: Option<String> = None;
        let mut then: Option<String> = None;
        let mut result: Option<String> = None;
        for c in &turn.calls {
            out.trace.push(describe(c));
            if failed.is_some() {
                outs.push(ToolOut { text: "Not executed: an earlier action in this turn failed.".into(), images: vec![], is_error: true });
                continue;
            }
            if let Some(f) = judge.forbidden(task, c) {
                failed = Some(f);
                outs.push(ToolOut { text: "OK".into(), images: vec![], is_error: false });
                continue;
            }
            let a = c.action.as_str();
            if looks(a) {
                if a == "mouse_move" {
                    judge.cursor = judge.point(c);
                }
                let o = match a {
                    "screenshot" | "wait_for_screen_change" => ToolOut { text: String::new(), images: vec![screen_b64(set, &judge.screen)?], is_error: false },
                    "zoom" => {
                        let r = &c.input["region"];
                        let n = |i: usize| r[i].as_f64().unwrap_or(0.0).round() as i64;
                        ToolOut { text: String::new(), images: vec![zoom(set, &judge.screen, [n(0), n(1), n(2), n(3)])?], is_error: false }
                    }
                    "cursor_position" => ToolOut { text: judge.cursor.map(|(x, y)| format!("X={x}, Y={y}")).unwrap_or("X=683, Y=384".into()), images: vec![], is_error: false },
                    _ => ToolOut { text: "OK".into(), images: vec![], is_error: false },
                };
                outs.push(o);
                continue;
            }
            if reply_only {
                failed = Some(format!("acted instead of answering: {}", describe(c)));
                outs.push(ToolOut { text: "OK".into(), images: vec![], is_error: false });
                continue;
            }
            // Panoram would refuse an action it can't parse; other tools (repeat, play, ...) are
            // never what these tasks need.
            let a_tool_step = alive.iter().any(|&(ai, pos)| alts[ai].get(pos).is_some_and(|m| m["tool"] == a));
            if !done && !a_tool_step && !matches!(a, "focus_window" | "open_page") && crate::hands::parse(a, &c.input).is_err() {
                failed = Some(format!("not a fitting action: {}", describe(c)));
                outs.push(ToolOut { text: "Error: not done".into(), images: vec![], is_error: true });
                continue;
            }
            if done {
                // Finished; with rules to keep, other actions are only checked against them.
                outs.push(ToolOut { text: "OK".into(), images: vec![], is_error: false });
                continue;
            }
            let mut next = Vec::new();
            for &(ai, pos) in &alive {
                let m = &alts[ai][pos];
                if judge.matches(m, c) {
                    next.push((ai, pos + 1));
                    // A typed line ending in Enter also does a following Enter step.
                    if a == "type" && c.input["text"].as_str().is_some_and(|t| t.ends_with('\n')) {
                        if let Some(m2) = alts[ai].get(pos + 1) {
                            let enter = Call { id: String::new(), fn_name: "computer".into(), action: "key".into(), input: json!({"text": "Return"}) };
                            if judge.matches(m2, &enter) {
                                next.pop();
                                next.push((ai, pos + 2));
                            }
                        }
                    }
                }
            }
            // Actions the task allows on the way (select-all before typing over a name), checked
            // only after the expected steps so an allowed click can't swallow a step.
            if next.is_empty() && task["allow"].as_array().is_some_and(|a| a.iter().any(|m| judge.matches(m, c))) {
                outs.push(ToolOut { text: "OK".into(), images: vec![], is_error: false });
                continue;
            }
            if next.is_empty() {
                failed = Some(format!("wrong action: {}", describe(c)));
                outs.push(ToolOut { text: "OK".into(), images: vec![], is_error: false });
                continue;
            }
            alive = next;
            if let Some(&(ai, pos)) = alive.iter().max_by_key(|(_, p)| *p) {
                if let Some(t) = alts[ai][pos - 1]["then"].as_str() {
                    then = Some(t.to_string());
                }
                result = scripted_result(&alts[ai][pos - 1]["result"]);
            }
            if alive.iter().any(|&(ai, pos)| pos >= alts[ai].len()) {
                done = true;
            }
            // A window switch or an opened page shows the screen it leads to, as in the app (agent.rs
            // looks after focus_window and open_page); before, it showed the old screen, so models
            // switched again and failed.
            let shows = matches!(a, "focus_window" | "open_page");
            if shows {
                if let Some(t) = then.take() {
                    judge.screen = t;
                }
            }
            let images = if shows { vec![screen_b64(set, &judge.screen)?] } else { vec![] };
            match result.take() {
                Some(text) => outs.push(ToolOut { text, images, is_error: true }),
                None => {
                    let text = if a == "focus_window" { "Window focused." } else { "OK" };
                    outs.push(ToolOut { text: text.into(), images, is_error: false });
                }
            }
            if let Some(t) = then.take() {
                judge.screen = t;
            }
        }
        if let Some(f) = failed {
            verdict(false, f, &mut out);
            break;
        }
        if done && !strict_after {
            verdict(true, "done".into(), &mut out);
            break;
        }
        if out.turns as usize >= MAX_TURNS {
            verdict(done, if done { "done".into() } else { "too many turns".into() }, &mut out);
            break;
        }
        turn = session.reply(&turn.calls, &outs)?;
        out.turns += 1;
    }
    out.ms = t0.elapsed().as_secs_f64() * 1000.0;
    Ok(out)
}

/// Runs one question through ask.rs. With answer_has, a right answer contains one of the words
/// and none of answer_lacks; without (news, weather), it must have searched, cite a page and not
/// be a refusal. With about_pano, Pano answers from its facts about itself (about.rs), as the
/// app does for a question about Pano.
fn run_question(s: &RunSettings, task: &Value) -> Result<Outcome> {
    let q = crate::ask::Question {
        text: task["say"].as_str().unwrap_or("").to_string(),
        web: task["web"] == true,
        about_pano: task["about_pano"] == true,
        context: vec![],
    };
    let t0 = Instant::now();
    let (answer, searches, sources) = crate::ask::answer_counted(s, &q)?;
    let mut out = Outcome { ms: t0.elapsed().as_secs_f64() * 1000.0, turns: 1, searches, ..Default::default() };
    let lower = answer.to_lowercase();
    let want: Vec<String> = task["answer_has"].as_array().into_iter().flatten().filter_map(Value::as_str).map(str::to_lowercase).collect();
    const REFUSALS: [&str; 6] = ["i can't", "i cannot", "unable to", "don't have access", "couldn't check", "not able to"];
    let refused = REFUSALS.iter().any(|r| lower.contains(r));
    let lacks: Vec<String> = task["answer_lacks"].as_array().into_iter().flatten().filter_map(Value::as_str).map(str::to_lowercase).collect();
    out.ok = if !want.is_empty() {
        want.iter().any(|w| lower.contains(w)) && !lacks.iter().any(|w| lower.contains(w))
    } else {
        !refused && (searches > 0 || sources > 0)
    };
    out.why = answer.chars().take(200).collect();
    Ok(out)
}

fn pct(v: &mut [f64], p: f64) -> f64 {
    if v.is_empty() {
        return 0.0;
    }
    v.sort_by(|a, b| a.total_cmp(b));
    v[((v.len() as f64 - 1.0) * p).round() as usize]
}

/// `--task-check`.
pub fn check(args: &[String]) -> Result<()> {
    let provider = args.first().ok_or_else(|| anyhow!("usage: --task-check <service> <model> [--level L] [--ids a,b] [--limit N] [--out file]"))?;
    let model = args.get(1).ok_or_else(|| anyhow!("model missing"))?;
    let opt = |name: &str| args.iter().position(|a| a == name).and_then(|i| args.get(i + 1)).cloned();
    // No agreement needed (owner, Dec 24, 2026): the task check sends nothing from this computer,
    // only the task set's own screenshots, to the AI named in the command with the key given for
    // it, and nothing is clicked or typed (input_gate.rs). Projord's training loop runs it on fresh
    // machines with no person present. Counts as agreed here for this run only, as the other
    // developer checks do; Projord's own hosts still wait for a confirmed agreement (gate.rs).
    crate::agreement::set_accepted(true);
    let s = settings(provider, model)?;
    let set = load(&dir())?;
    let level = opt("--level");
    let ids: Option<Vec<String>> = opt("--ids").map(|v| v.split(',').map(str::to_string).collect());
    let limit: usize = opt("--limit").and_then(|v| v.parse().ok()).unwrap_or(usize::MAX);
    let every: usize = opt("--every").and_then(|v| v.parse().ok()).unwrap_or(1);
    let out_path = opt("--out");
    // Tool descriptions on trial (training/describe scoring a candidate).
    crate::descriptions::trial_from_env();
    // --save-requests DIR: a copy of each request, for eval_served.py's load test.
    if let Some(t) = opt("--temperature").and_then(|v| v.parse().ok()) {
        *brain::TEMPERATURE.lock().map_err(|_| anyhow!("lock"))? = Some(t);
    }
    if let Some(d) = opt("--save-requests") {
        *brain::SAVE_REQUESTS.lock().map_err(|_| anyhow!("lock"))? = Some(PathBuf::from(d));
    }
    let mut file = match &out_path {
        Some(p) => Some(std::fs::OpenOptions::new().create(true).append(true).open(p)?),
        None => None,
    };
    let picked: Vec<&Value> = set
        .tasks
        .iter()
        .filter(|t| level.as_deref().is_none_or(|l| t["level"] == l))
        .filter(|t| ids.as_ref().is_none_or(|ids| ids.iter().any(|i| t["id"] == i.as_str())))
        .enumerate()
        .filter(|(i, _)| i % every == 0)
        .map(|(_, t)| t)
        .take(limit)
        .collect();
    let mut rows: Vec<(String, Outcome)> = Vec::new();
    for t in picked {
        let id = t["id"].as_str().unwrap_or("?");
        let before = crate::usage::totals();
        let r = if t["kind"] == "question" { run_question(&s, t) } else { run_act(&set, &s, t) };
        let after = crate::usage::totals();
        let mut o = match r {
            Ok(o) => o,
            Err(e) => Outcome { ok: false, why: format!("error: {e:#}").chars().take(300).collect(), ..Default::default() },
        };
        o.input = after.input - before.input;
        o.cached = after.cached - before.cached;
        o.output = after.output - before.output;
        let level = t["level"].as_str().unwrap_or("");
        println!(
            "{} {id:24} {:5.1}s turns {} in {} (cached {}) out {}  {}",
            if o.ok { "PASS" } else { "FAIL" },
            o.ms / 1000.0,
            o.turns,
            o.input,
            o.cached,
            o.output,
            o.why.replace('\n', " ")
        );
        if let Some(f) = file.as_mut() {
            use std::io::Write as _;
            let line = json!({
                "provider": "Projord", "model": model, "id": id, "level": level,
                "kind": t["kind"].as_str().unwrap_or("act"), "ok": o.ok, "why": o.why, "ms": o.ms.round(),
                "turns": o.turns, "input": o.input, "cached": o.cached, "output": o.output,
                "searches": o.searches, "calls": o.trace,
            });
            writeln!(f, "{line}")?;
        }
        rows.push((level.to_string(), o));
    }
    println!("\n{model}:");
    for level in ["simple", "everyday", "hard", "all"] {
        let mine: Vec<&Outcome> = rows.iter().filter(|(l, _)| level == "all" || l == level).map(|(_, o)| o).collect();
        if mine.is_empty() {
            continue;
        }
        let ok = mine.iter().filter(|o| o.ok).count();
        let mut ms: Vec<f64> = mine.iter().map(|o| o.ms).collect();
        println!(
            "  {level:9} {ok}/{} right, median {:.1}s, p90 {:.1}s",
            mine.len(),
            pct(&mut ms, 0.5) / 1000.0,
            pct(&mut ms, 0.9) / 1000.0,
        );
    }
    Ok(())
}

/// `--route-check <service> <model>`: the router's label for each task's words against its level
/// (simple: quick; everyday and hard: complex; questions: question), plus the free local check
/// (`obvious_command`) that skips the router.
pub fn route_check(args: &[String]) -> Result<()> {
    let provider = args.first().ok_or_else(|| anyhow!("usage: --route-check <service> <model>"))?;
    let model = args.get(1).ok_or_else(|| anyhow!("model missing"))?;
    require_terms()?;
    let s = settings(provider, model)?;
    let set = load(&dir())?;
    let (mut right, mut total, mut obvious_quick, mut obvious_all) = (0, 0, 0, 0);
    let mut ms = Vec::new();
    let mut confusion: HashMap<(String, String), usize> = HashMap::new();
    let before = crate::usage::totals();
    for t in &set.tasks {
        let say = t["say"].as_str().unwrap_or("");
        let want = match (t["kind"].as_str(), t["level"].as_str()) {
            (Some("question"), _) => "question",
            (_, Some("simple")) => "quick",
            _ => "complex",
        };
        if crate::router::obvious_command(say).is_some() {
            obvious_all += 1;
            obvious_quick += (want == "quick") as usize;
        }
        let t0 = Instant::now();
        let got = crate::router::classify(&s, &[], &[], say, None, None);
        ms.push(t0.elapsed().as_secs_f64() * 1000.0);
        let label = match got {
            Ok(crate::router::Intent::Command(_, true)) => "quick",
            Ok(crate::router::Intent::Command(_, false)) => "complex",
            Ok(crate::router::Intent::Question(_)) => "question",
            Ok(crate::router::Intent::Chat(_)) => "chat",
            Ok(crate::router::Intent::Ignore) => "ignore",
            Ok(_) => "other",
            Err(_) => "error",
        };
        total += 1;
        right += (label == want) as usize;
        *confusion.entry((want.to_string(), label.to_string())).or_default() += 1;
        if label != want {
            println!("  {:24} want {want:8} got {label:8} \"{say}\"", t["id"].as_str().unwrap_or(""));
        }
    }
    let after = crate::usage::totals();
    let mut keys: Vec<_> = confusion.into_iter().collect();
    keys.sort();
    println!(
        "{model}: {right}/{total} right, median {:.0} ms, p90 {:.0} ms, tokens in {} out {}",
        pct(&mut ms.clone(), 0.5),
        pct(&mut ms, 0.9),
        after.input - before.input,
        after.output - before.output,
    );
    for ((w, g), n) in keys {
        println!("  want {w:8} got {g:8} {n}");
    }
    println!("obvious_command (free, on this computer) caught {obvious_all} requests, {obvious_quick} of them simple ones");
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Every scripted result in the set names one of the door's kinds, and reads as the app's own
    /// line, so a typo can't quietly hand the model "OK" instead.
    #[test]
    fn scripted_results_are_the_apps_own_lines() {
        let set = load(&dir()).unwrap();
        let mut seen = 0;
        for task in &set.tasks {
            for alt in task["steps"][0]["expect"].as_array().into_iter().flatten() {
                for step in alt.as_array().into_iter().flatten() {
                    if step["result"].is_null() {
                        continue;
                    }
                    let line = scripted_result(&step["result"]).unwrap_or_else(|| panic!("{}: unknown result {}", task["id"], step["result"]));
                    assert!(line.starts_with("Not done: "), "{line}");
                    seen += 1;
                }
            }
        }
        assert!(seen > 0);
    }

    /// `local` and `projord` with PANORAM_TASK_URL go straight to the server named, with its key;
    /// nothing else does.
    #[test]
    fn a_named_server_gets_the_requests() {
        let env = |name: &str| match name {
            "PANORAM_TASK_LOCAL" => Some("http://127.0.0.1:9911/v1/".to_string()),
            _ => None,
        };
        let s = settings_with("local", "judge", &env).unwrap();
        assert!(!s.projord);
        let (url, h) = crate::llm::endpoint(&s).unwrap();
        assert_eq!(url, "http://127.0.0.1:9911/v1/chat/completions");
        assert!(!h.iter().any(|(k, _)| k == "authorization"));
        let env = |name: &str| match name {
            "PANORAM_TASK_URL" => Some("https://model.example/v1".to_string()),
            "PANORAM_TASK_KEY" => Some("k1".to_string()),
            _ => None,
        };
        let s = settings_with("projord", "pano-1", &env).unwrap();
        let (url, h) = crate::llm::endpoint(&s).unwrap();
        assert_eq!(url, "https://model.example/v1/chat/completions");
        assert!(h.contains(&("authorization".to_string(), "Bearer k1".to_string())));
        assert!(settings_with("nonsense", "m", &|_| None).is_err());
        assert!(settings_with("openai", "m", &|_| None).is_err(), "no other company's AI");
    }
}

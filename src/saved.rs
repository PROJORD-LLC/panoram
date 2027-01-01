//! Saved tasks (plan V: desktop step 1, decision V1, and plan AD decision 2).
//!
//! Every plan code carries out in a task (a sheet plan, a Power Query, a fill, a file move) is
//! noted as a step ([`record`]). `save_task` keeps the task's steps under a name, and the task
//! then runs again with no AI call:
//!
//! - **By voice** (engine/local.rs `saved_task`): a request that is only "do / run / start" and a
//!   saved task's name is recognised by code on this computer, as Pano's own controls are, and
//!   starts at once. Only those words: anything more goes to the router and the main model.
//! - **By the main model** (`saved_task` with `run`).
//! - **By a trigger** (decision V1): a time of day, or a file arriving in a folder. Each waits
//!   for an event (the file system's notice of the new file; for a time, the one wait until it),
//!   and setting one up goes through the door as a `standing_rule`: Pano asks by name and only
//!   the spoken yes sets it.
//!
//! A run that meets something unexpected (a missing file or column, a check that doesn't match)
//! stops there, says so, and leaves what it found in the conversation for the main model. Steps
//! that touch different files run at the same time (desktop step 4); a send waits for the steps
//! before it. Anything risky inside a run still asks through the door when it runs.
//!
//! **Automations that send** (decision AD2): `automation` sets up a saved task that sends a
//! message through a connected service on a trigger. Setting it up asks one `standing_rule`
//! question naming the recipients, the message and the schedule; that yes covers exactly those
//! sends each time it runs ([`Rule`]). A run whose send differs in any way stops instead of
//! sending; any change to an automation asks again. Everything else keeps one yes per action.

use crate::copies::FilesPlan;
use crate::sheets::work::{Query, SheetPlan};
use crate::sheets::JobSpec;
use crate::ui_state::UiHandle;
use anyhow::{bail, Context, Result};
use chrono::{Datelike, NaiveTime, Timelike, Weekday};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock};

pub const SAVE_TOOL: &str = "save_task";
pub const TASK_TOOL: &str = "saved_task";
pub const AUTOMATION_TOOL: &str = "automation";
pub const TOOL_NAMES: &[&str] = &[SAVE_TOOL, TASK_TOOL, AUTOMATION_TOOL];

/// Until the open model writes these tools' descriptions (descriptions.rs), they go with this
/// mark: descriptions steer the model, so they aren't written here.
pub const UNWRITTEN: &str = "(description not written yet)";

/// One step a saved task repeats.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Step {
    Sheet(SheetPlan),
    Query(Query),
    Fill(JobSpec),
    Files(FilesPlan),
    Send(Send),
}

/// A message sent through a connected service. `{date}`, `{weekday}` and `{month}` in the
/// arguments' text are filled in when it runs.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Send {
    pub service: String,
    pub tool: String,
    pub arguments: Value,
}

/// What starts a saved task besides asking for it.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "on", rename_all = "snake_case")]
pub enum Trigger {
    /// A time of day ("09:00"), on these days (none: every day).
    Time {
        at: String,
        #[serde(default)]
        days: Vec<String>,
    },
    /// A file whose name matches `pattern` ("*.csv") arriving in `folder`.
    File { folder: String, pattern: String },
}

/// The standing permission an automation's yes gave: exactly these sends, on this trigger.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Rule {
    pub recipients: Vec<String>,
    /// A fingerprint of the sends and the trigger as they were when the person said yes.
    pub fingerprint: String,
    /// When the yes was given.
    pub granted: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Task {
    pub name: String,
    pub steps: Vec<Step>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub trigger: Option<Trigger>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rule: Option<Rule>,
    /// The file the last file-triggered run was for, so one file starts one run.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_file: Option<String>,
}

// ---------- steps noted as they're carried out ----------

/// Steps carried out, by the lane (task) that carried them out, newest last.
static DONE: Mutex<Vec<(u64, Vec<Step>)>> = Mutex::new(Vec::new());

/// Notes a step code carried out in this task (sheets, copies).
pub fn record(step: Step) {
    let me = crate::lanes::here().unwrap_or(0);
    let mut d = DONE.lock().unwrap_or_else(|e| e.into_inner());
    match d.iter_mut().find(|(k, _)| *k == me) {
        Some((_, v)) => v.push(step),
        None => d.push((me, vec![step])),
    }
    let extra = d.len().saturating_sub(8);
    d.drain(..extra);
}

/// This task's steps, or the last ended task's when this one has none.
fn recorded() -> Vec<Step> {
    let me = crate::lanes::here().unwrap_or(0);
    let d = DONE.lock().unwrap_or_else(|e| e.into_inner());
    if let Some((_, v)) = d.iter().find(|(k, v)| *k == me && !v.is_empty()) {
        return v.clone();
    }
    let running: Vec<u64> = crate::lanes::running().iter().map(|r| r.id).collect();
    d.iter().rev().find(|(k, v)| !running.contains(k) && !v.is_empty()).map(|(_, v)| v.clone()).unwrap_or_default()
}

// ---------- storage ----------

fn dir() -> PathBuf {
    #[cfg(test)]
    if let Some(d) = TEST_DIR.with(|d| d.borrow().clone()) {
        return d;
    }
    crate::config::app_dir().join("tasks")
}

#[cfg(test)]
thread_local! {
    static TEST_DIR: std::cell::RefCell<Option<PathBuf>> = const { std::cell::RefCell::new(None) };
}

fn key(name: &str) -> String {
    let k: String = name.to_lowercase().chars().map(|c| if c.is_alphanumeric() { c } else { '-' }).collect();
    k.split('-').filter(|s| !s.is_empty()).collect::<Vec<_>>().join("-")
}

pub fn all() -> Vec<Task> {
    let Ok(rd) = std::fs::read_dir(dir()) else { return Vec::new() };
    let mut v: Vec<Task> = rd.flatten().filter(|e| e.path().extension().is_some_and(|x| x == "json")).filter_map(|e| serde_json::from_slice(&std::fs::read(e.path()).ok()?).ok()).collect();
    v.sort_by(|a, b| a.name.to_lowercase().cmp(&b.name.to_lowercase()));
    v
}

fn find(name: &str) -> Option<Task> {
    let k = key(name);
    let all = all();
    all.iter().find(|t| key(&t.name) == k).cloned().or_else(|| all.into_iter().find(|t| !k.is_empty() && (key(&t.name).contains(&k) || k.contains(&key(&t.name)))))
}

fn store(t: &Task) -> Result<()> {
    let k = key(&t.name);
    if k.is_empty() {
        bail!("give the task a name with letters in it");
    }
    std::fs::create_dir_all(dir())?;
    std::fs::write(dir().join(format!("{k}.json")), serde_json::to_vec_pretty(t)?)?;
    SCHEDULE.notify();
    Ok(())
}

fn remove(name: &str) -> Result<String> {
    let t = find(name).with_context(|| format!("no saved task called \"{name}\""))?;
    std::fs::remove_file(dir().join(format!("{}.json", key(&t.name))))?;
    SCHEDULE.notify();
    Ok(t.name)
}

/// Saved tasks' names, for the AI's request text.
pub fn names() -> Vec<String> {
    all().into_iter().map(|t| t.name).collect()
}

// ---------- the tools ----------

pub fn tools() -> Vec<(&'static str, String, Value)> {
    let trigger = json!({ "type": "object", "properties": {
        "on": { "type": "string", "enum": ["time", "file"] },
        "at": { "type": "string" },
        "days": { "type": "array", "items": { "type": "string", "enum": ["mon", "tue", "wed", "thu", "fri", "sat", "sun"] } },
        "folder": { "type": "string" },
        "pattern": { "type": "string" }
    }, "required": ["on"] });
    vec![
        (SAVE_TOOL, UNWRITTEN.into(), json!({ "type": "object", "properties": { "name": { "type": "string" } }, "required": ["name"] })),
        (TASK_TOOL, UNWRITTEN.into(), json!({ "type": "object", "properties": {
            "action": { "type": "string", "enum": ["list", "run", "remove", "trigger", "untrigger"] },
            "name": { "type": "string" },
            "trigger": trigger.clone()
        }, "required": ["action"] })),
        (AUTOMATION_TOOL, UNWRITTEN.into(), json!({ "type": "object", "properties": {
            "name": { "type": "string" },
            "service": { "type": "string" },
            "tool": { "type": "string" },
            "arguments": { "type": "object" },
            "trigger": trigger,
            "with_steps": { "type": "boolean" }
        }, "required": ["name", "service", "tool", "arguments", "trigger"] })),
    ]
}

/// Runs one of the tools inside a task: questions go through the door in that task.
pub fn run_tool(name: &str, input: &Value, ui: &UiHandle) -> Result<String> {
    let s = |k: &str| input[k].as_str().map(str::trim).filter(|v| !v.is_empty()).map(str::to_string);
    match name {
        SAVE_TOOL => save(&s("name").context("give name")?),
        TASK_TOOL => match s("action").as_deref().unwrap_or("") {
            "list" => Ok(list()),
            "run" => {
                let t = find(&s("name").context("give name")?).context("no saved task by that name")?;
                let r = run(&t, &Asker::InTask, ui);
                Ok(r.text(&t.name))
            }
            "remove" => Ok(format!("Removed the saved task {}.", remove(&s("name").context("give name")?)?)),
            "trigger" => {
                let mut t = find(&s("name").context("give name")?).context("no saved task by that name")?;
                let tr: Trigger = serde_json::from_value(input["trigger"].clone()).context("the trigger isn't in the expected shape")?;
                check_trigger(&tr)?;
                if t.steps.iter().any(|s| matches!(s, Step::Send(_))) {
                    bail!("{} sends messages; change its trigger with automation, which asks about the sends too", t.name);
                }
                crate::door::ask_standing(&format!("Should I run {} {}?", t.name, when(&tr)), &format!("run {} {}", t.name, when(&tr)))?;
                t.trigger = Some(tr.clone());
                store(&t)?;
                Ok(format!("{} now runs {} with no AI call.", t.name, when(&tr)))
            }
            "untrigger" => {
                let mut t = find(&s("name").context("give name")?).context("no saved task by that name")?;
                let had = t.trigger.take().context("that task has no trigger")?;
                t.rule = None;
                store(&t)?;
                Ok(format!("{} no longer runs {}.", t.name, when(&had)))
            }
            other => bail!("unknown action \"{other}\": list, run, remove, trigger or untrigger"),
        },
        AUTOMATION_TOOL => {
            let send = Send { service: s("service").context("give service")?, tool: s("tool").context("give tool")?, arguments: input["arguments"].clone() };
            let tr: Trigger = serde_json::from_value(input["trigger"].clone()).context("the trigger isn't in the expected shape")?;
            let mut steps = if input["with_steps"].as_bool().unwrap_or(false) { recorded().into_iter().filter(|s| !matches!(s, Step::Send(_))).collect() } else { vec![] };
            steps.push(Step::Send(send));
            automate(&s("name").context("give name")?, steps, tr, &|q, doing| crate::door::ask_standing(q, doing))
        }
        _ => bail!("unknown tool {name}"),
    }
}

fn save(name: &str) -> Result<String> {
    let steps = recorded();
    if steps.is_empty() {
        bail!("nothing carried out by code in this task to save yet (sheet plans, Power Query, fills and file moves are)");
    }
    // Saving over a task keeps its trigger only when it sends nothing: an automation's steps
    // change only through `automation`, which asks again.
    let old = find(name).filter(|t| key(&t.name) == key(name));
    if old.as_ref().is_some_and(|t| t.rule.is_some()) {
        bail!("{name} is an automation that sends; set it up again with automation");
    }
    let t = Task { name: name.to_string(), steps, trigger: old.and_then(|t| t.trigger), rule: None, last_file: None };
    store(&t)?;
    Ok(format!("Saved the task {name} ({}). It runs again with no AI call when the user asks for it by name.", describe_steps(&t.steps)))
}

fn describe_steps(steps: &[Step]) -> String {
    let n = steps.len();
    format!("{n} step{}", if n == 1 { "" } else { "s" })
}

fn list() -> String {
    let all = all();
    if all.is_empty() {
        return "No saved tasks.".into();
    }
    all.iter()
        .map(|t| {
            let mut l = format!("{}: {}", t.name, describe_steps(&t.steps));
            if let Some(tr) = &t.trigger {
                l.push_str(&format!(", runs {}", when(tr)));
            }
            if let Some(r) = &t.rule {
                l.push_str(&format!(", sends to {} without asking each time", r.recipients.join(", ")));
            }
            l
        })
        .collect::<Vec<_>>()
        .join("\n")
}

/// Sets up an automation that sends: one standing-rule question names the recipients, the
/// message and the schedule, and only its yes saves it.
fn automate(name: &str, steps: Vec<Step>, tr: Trigger, ask: &dyn Fn(&str, &str) -> Result<()>) -> Result<String> {
    check_trigger(&tr)?;
    let sends: Vec<&Send> = steps.iter().filter_map(|s| if let Step::Send(x) = s { Some(x) } else { None }).collect();
    let recipients = recipients_of(&sends);
    if recipients.is_empty() {
        bail!("the message names no recipient (to, cc, bcc, recipients or attendees)");
    }
    let what = sends.iter().map(|s| subject_of(&s.arguments).map(|x| format!("\u{201c}{x}\u{201d}")).unwrap_or_else(|| "the message".into())).collect::<Vec<_>>().join(" and ");
    let service = sends.first().map(|s| s.service.clone()).unwrap_or_default();
    let question = format!("Should I send {what} to {} through {service} {}, without asking each time?", recipients.join(", "), when(&tr));
    ask(&question, &format!("send {what} to {} {}", recipients.join(", "), when(&tr)))?;
    let t = Task {
        name: name.to_string(),
        rule: Some(Rule { recipients: recipients.clone(), fingerprint: fingerprint(&steps, &tr), granted: chrono::Local::now().to_rfc3339() }),
        steps,
        trigger: Some(tr.clone()),
        last_file: None,
    };
    store(&t)?;
    Ok(format!("Set up {name}: it sends {what} to {} {} with no AI call, and stops instead if a send would differ.", recipients.join(", "), when(&tr)))
}

/// The steps' sends and the trigger, as the yes covered them.
fn fingerprint(steps: &[Step], tr: &Trigger) -> String {
    use sha2::{Digest, Sha256};
    let sends: Vec<&Step> = steps.iter().filter(|s| matches!(s, Step::Send(_))).collect();
    let text = serde_json::to_string(&json!({ "sends": sends, "trigger": tr })).unwrap_or_default();
    Sha256::digest(text.as_bytes()).iter().map(|b| format!("{b:02x}")).collect()
}

const RECIPIENT_KEYS: &[&str] = &["to", "cc", "bcc", "recipients", "recipient", "attendees", "emails", "email"];

fn recipients_of(sends: &[&Send]) -> Vec<String> {
    fn gather(v: &Value, out: &mut Vec<String>) {
        match v {
            Value::String(s) => out.extend(s.split([',', ';']).map(|x| x.trim().to_lowercase()).filter(|x| !x.is_empty())),
            Value::Array(a) => a.iter().for_each(|x| gather(x, out)),
            Value::Object(o) => o.get("email").or_else(|| o.get("address")).into_iter().for_each(|x| gather(x, out)),
            _ => {}
        }
    }
    let mut out = Vec::new();
    for s in sends {
        if let Some(o) = s.arguments.as_object() {
            for (k, v) in o {
                if RECIPIENT_KEYS.contains(&k.to_lowercase().as_str()) {
                    gather(v, &mut out);
                }
            }
        }
    }
    out.sort();
    out.dedup();
    out
}

fn subject_of(args: &Value) -> Option<String> {
    ["subject", "title", "summary"].iter().find_map(|k| args[*k].as_str()).map(str::to_string)
}

// ---------- triggers ----------

const DAYS: [(&str, Weekday); 7] = [("mon", Weekday::Mon), ("tue", Weekday::Tue), ("wed", Weekday::Wed), ("thu", Weekday::Thu), ("fri", Weekday::Fri), ("sat", Weekday::Sat), ("sun", Weekday::Sun)];

fn day(s: &str) -> Option<Weekday> {
    let s = s.trim().to_lowercase();
    DAYS.iter().find(|(d, _)| s.starts_with(d)).map(|(_, w)| *w)
}

fn check_trigger(t: &Trigger) -> Result<()> {
    match t {
        Trigger::Time { at, days } => {
            NaiveTime::parse_from_str(at.trim(), "%H:%M").with_context(|| format!("\"{at}\" isn't a time like 09:00"))?;
            if let Some(d) = days.iter().find(|d| day(d).is_none()) {
                bail!("\"{d}\" isn't a day (mon to sun)");
            }
        }
        Trigger::File { folder, pattern } => {
            if !Path::new(folder).is_dir() {
                bail!("{folder} isn't a folder");
            }
            if pattern.trim().is_empty() {
                bail!("give the file name pattern, like *.csv");
            }
        }
    }
    Ok(())
}

/// "every day at 09:00", "on Mondays and Fridays at 17:30", "when a file like *.csv arrives in Downloads".
fn when(t: &Trigger) -> String {
    match t {
        Trigger::Time { at, days } if days.is_empty() => format!("every day at {at}"),
        Trigger::Time { at, days } => {
            let names: Vec<String> = days.iter().filter_map(|d| day(d)).map(|w| format!("{w:?}").replace("Mon", "Monday").replace("Tue", "Tuesday").replace("Wed", "Wednesday").replace("Thu", "Thursday").replace("Fri", "Friday").replace("Sat", "Saturday").replace("Sun", "Sunday") + "s").collect();
            let list = match names.len() {
                0 | 1 => names.join(""),
                n => format!("{} and {}", names[..n - 1].join(", "), names[n - 1]),
            };
            format!("on {list} at {at}")
        }
        Trigger::File { folder, pattern } => format!("when a file like {pattern} arrives in {}", Path::new(folder).file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_else(|| folder.clone())),
    }
}

/// The next time a time trigger is due after `now`.
fn next_time(t: &Trigger, now: chrono::DateTime<chrono::Local>) -> Option<chrono::DateTime<chrono::Local>> {
    let Trigger::Time { at, days } = t else { return None };
    let at = NaiveTime::parse_from_str(at.trim(), "%H:%M").ok()?;
    let days: Vec<Weekday> = days.iter().filter_map(|d| day(d)).collect();
    (0..8).find_map(|k| {
        let date = now.date_naive() + chrono::Duration::days(k);
        if !days.is_empty() && !days.contains(&date.weekday()) {
            return None;
        }
        let when = date.and_time(at).and_local_timezone(chrono::Local).earliest()?;
        (when > now).then_some(when)
    })
}

/// Woken when a task or its trigger changes, and by the file watcher.
static SCHEDULE: crate::waits::Signal = crate::waits::Signal::new();

struct Handles {
    ui: UiHandle,
    speak: crate::voice::Speak,
}

/// The window and voice of the controller running now (each wake starts a new one).
static HANDLES: Mutex<Option<Handles>> = Mutex::new(None);
static STARTED: OnceLock<()> = OnceLock::new();

fn handles() -> Option<(UiHandle, crate::voice::Speak)> {
    HANDLES.lock().unwrap_or_else(|e| e.into_inner()).as_ref().map(|h| (h.ui.clone(), h.speak.clone()))
}

/// When the controller starts: runs speak through its window and voice, and the first time,
/// triggers begin listening (the time trigger's wait, the file watcher).
pub fn start(ui: UiHandle, speak: crate::voice::Speak) {
    *HANDLES.lock().unwrap_or_else(|e| e.into_inner()) = Some(Handles { ui, speak });
    if STARTED.set(()).is_err() {
        return;
    }
    let _ = std::thread::Builder::new().name("saved task times".into()).spawn(times);
    let _ = std::thread::Builder::new().name("saved task files".into()).spawn(files);
}

/// Waits until the next time trigger, runs what's due, and waits again; a change to the tasks
/// wakes it early.
fn times() {
    let mut seen = SCHEDULE.seen();
    let mut last = chrono::Local::now();
    loop {
        let now = chrono::Local::now();
        // Triggers due between the last look and now run once.
        for t in all() {
            if let Some(tr @ Trigger::Time { .. }) = &t.trigger {
                if next_time(tr, last).is_some_and(|at| at <= now) {
                    start_run(t.clone(), Started::Trigger);
                }
            }
        }
        last = now;
        let next = all().iter().filter_map(|t| t.trigger.as_ref().and_then(|tr| next_time(tr, now))).min();
        // A minute at most, so a change of the computer's clock or time zone is noticed.
        let wait = next.map(|n| (n - now).to_std().unwrap_or_default()).unwrap_or(std::time::Duration::from_secs(60)).min(std::time::Duration::from_secs(60));
        seen = SCHEDULE.wait_timeout(seen, wait.max(std::time::Duration::from_millis(200)));
    }
}

/// Watches each file trigger's folder through the system's own notices and runs the task when a
/// matching file arrives (created, or renamed into its name when a download finishes).
fn files() {
    use notify::{RecursiveMode, Watcher};
    let (tx, rx) = std::sync::mpsc::channel::<notify::Result<notify::Event>>();
    let Ok(mut watcher) = notify::recommended_watcher(tx) else { return };
    let mut watched: Vec<PathBuf> = Vec::new();
    let mut seen = SCHEDULE.seen();
    let rewatch = |watcher: &mut notify::RecommendedWatcher, watched: &mut Vec<PathBuf>| {
        let want: Vec<PathBuf> = all().iter().filter_map(|t| if let Some(Trigger::File { folder, .. }) = &t.trigger { Some(PathBuf::from(folder)) } else { None }).collect();
        for w in watched.iter().filter(|w| !want.contains(w)) {
            let _ = watcher.unwatch(w);
        }
        for w in want.iter().filter(|w| !watched.contains(w)) {
            let _ = watcher.watch(w, RecursiveMode::NonRecursive);
        }
        *watched = want;
    };
    rewatch(&mut watcher, &mut watched);
    // The task list changing wakes this through a second channel message.
    let (wake_tx, wake_rx) = std::sync::mpsc::channel::<()>();
    let _ = std::thread::Builder::new().name("saved task changes".into()).spawn(move || loop {
        seen = SCHEDULE.wait(seen);
        if wake_tx.send(()).is_err() {
            return;
        }
    });
    let events = std::thread::Builder::new().name("saved task events".into()).spawn(move || {
        for ev in rx.into_iter().flatten() {
            if !matches!(ev.kind, notify::EventKind::Create(_) | notify::EventKind::Modify(notify::event::ModifyKind::Name(_))) {
                continue;
            }
            for p in ev.paths {
                arrived(&p);
            }
        }
    });
    if events.is_err() {
        return;
    }
    while wake_rx.recv().is_ok() {
        rewatch(&mut watcher, &mut watched);
    }
}

/// A file appeared: tasks waiting for a file like it in that folder run, once for that file.
fn arrived(p: &Path) {
    let name = p.file_name().map(|n| n.to_string_lossy().to_lowercase()).unwrap_or_default();
    // Partial downloads are renamed when they finish; that rename is the arrival.
    if name.ends_with(".crdownload") || name.ends_with(".part") || name.ends_with(".tmp") || name.ends_with(".panoram-part") || name.starts_with("~$") || !p.is_file() {
        return;
    }
    for mut t in all() {
        let Some(Trigger::File { folder, pattern }) = &t.trigger else { continue };
        if p.parent() != Some(Path::new(folder)) || !crate::copies::matches(&pattern.to_lowercase(), &name) {
            continue;
        }
        let file = p.display().to_string();
        if t.last_file.as_deref() == Some(file.as_str()) {
            continue;
        }
        t.last_file = Some(file);
        let _ = store(&t);
        start_run(t, Started::Trigger);
    }
}

// ---------- running ----------

#[derive(Clone, Copy, PartialEq, Eq)]
enum Started {
    Voice,
    Trigger,
}

/// How a run asks the door: inside the AI's task, or out loud from the background.
pub enum Asker {
    InTask,
    Background { ui: UiHandle, speak: crate::voice::Speak, cancel: Arc<AtomicBool> },
}

impl Asker {
    fn write(&self, w: &crate::door::Write, place: &str) -> Result<()> {
        match self {
            Asker::InTask => crate::door::write(w, place),
            Asker::Background { ui, speak, cancel } => crate::door::write_from(ui, speak, cancel, w, place),
        }
    }

    fn files(&self, removes: u64, replaces: u64, place: &str) -> Result<()> {
        match self {
            Asker::InTask => crate::door::files(removes, replaces, place),
            Asker::Background { ui, speak, cancel } => crate::door::files_from(ui, speak, cancel, removes, replaces, place),
        }
    }

    fn stopped(&self) -> bool {
        match self {
            Asker::InTask => crate::lanes::stopped_here(),
            Asker::Background { cancel, .. } => cancel.load(Ordering::Relaxed),
        }
    }
}

/// How a run went.
#[derive(Debug, Default)]
pub struct Ran {
    pub done: Vec<String>,
    /// What stopped it, when something did.
    pub stopped: Option<String>,
}

impl Ran {
    pub fn text(&self, name: &str) -> String {
        let mut t = match &self.stopped {
            None => format!("Ran {name} with no AI call: {}.", self.done.join("; ")),
            Some(why) => format!("{name} stopped: {why}."),
        };
        if self.stopped.is_some() && !self.done.is_empty() {
            t.push_str(&format!(" Done before that: {}.", self.done.join("; ")));
        }
        t
    }
}

/// Starts a saved task asked for by voice (engine/local.rs): its own lane, so "stop" stops it.
pub fn start_by_voice(name: &str) -> bool {
    let Some(t) = find(name) else { return false };
    if handles().is_none() {
        return false;
    }
    start_run(t, Started::Voice);
    true
}

fn start_run(t: Task, how: Started) {
    let Some((ui, speak)) = handles() else { return };
    let cancel = Arc::new(AtomicBool::new(false));
    let lane = crate::lanes::open(&t.name, cancel.clone());
    let (ui, speak) = (ui.for_lane(lane), speak.for_lane(lane));
    let _ = std::thread::Builder::new().name("saved task".into()).spawn(move || {
        let _lane = crate::lanes::enter(lane);
        let _busy = ui.busy();
        if how == Started::Voice {
            let _ = speak.send(format!("Running {}.", t.name));
        }
        ui.status(format!("Running {}", t.name));
        let asker = Asker::Background { ui: ui.clone(), speak: speak.clone(), cancel };
        let r = run(&t, &asker, &ui);
        let text = r.text(&t.name);
        ui.log(text.clone());
        crate::logs::append("saved-task", &text);
        match &r.stopped {
            None if how == Started::Voice => {
                let _ = speak.send(format!("Finished {}.", t.name));
            }
            None => {}
            Some(_) => {
                ui.message(format!("{} stopped partway.", t.name));
                let _ = speak.send(format!("{} stopped partway.", t.name));
            }
        }
        // What happened joins the conversation the main model sees next.
        crate::conversation::note_pano(&text);
    });
}

/// Runs the steps: those that touch different files side by side, a send after everything
/// before it; the first that fails stops the run.
pub fn run(t: &Task, ask: &Asker, ui: &UiHandle) -> Ran {
    let mut ran = Ran::default();
    if let Some(rule) = &t.rule {
        let tr = t.trigger.clone().unwrap_or(Trigger::Time { at: String::new(), days: vec![] });
        if rule.fingerprint != fingerprint(&t.steps, &tr) {
            ran.stopped = Some("its sends or trigger changed since the yes that set it up, so nothing was sent".into());
            return ran;
        }
    }
    for batch in batches(&t.steps) {
        if ask.stopped() {
            ran.stopped = Some("stopped by the user".into());
            return ran;
        }
        let results: Vec<Result<String>> = if batch.len() == 1 {
            vec![step(&t.steps[batch[0]], t, ask, ui)]
        } else {
            let lane = crate::lanes::here();
            std::thread::scope(|s| {
                let hs: Vec<_> = batch.iter().map(|&i| s.spawn(move || crate::lanes::as_lane(lane, || step(&t.steps[i], t, ask, ui)))).collect();
                hs.into_iter().map(|h| h.join().unwrap_or_else(|_| Err(anyhow::anyhow!("a step failed")))).collect()
            })
        };
        for r in results {
            match r {
                Ok(l) => ran.done.push(l),
                Err(e) => {
                    ran.stopped.get_or_insert(format!("{e:#}"));
                }
            }
        }
        if ran.stopped.is_some() {
            return ran;
        }
    }
    ran
}

/// Groups steps that can run at the same time: consecutive steps touching different files; a
/// send always waits for the steps before it.
fn batches(steps: &[Step]) -> Vec<Vec<usize>> {
    let mut out: Vec<Vec<usize>> = Vec::new();
    let mut touched: Vec<String> = Vec::new();
    for (i, s) in steps.iter().enumerate() {
        let t = touches(s);
        let joins = !matches!(s, Step::Send(_)) && out.last().is_some_and(|b| b.iter().all(|&k| !matches!(steps[k], Step::Send(_)))) && t.iter().all(|x| !touched.contains(x)) && !t.is_empty();
        if joins {
            out.last_mut().expect("a batch").push(i);
            touched.extend(t);
        } else {
            out.push(vec![i]);
            touched = t;
        }
    }
    out
}

/// The files or workbooks a step reads or writes, lower-case.
fn touches(s: &Step) -> Vec<String> {
    let mut v: Vec<String> = match s {
        Step::Sheet(p) => {
            let mut v: Vec<String> = p.file.iter().chain(p.workbook.iter()).cloned().collect();
            for op in &p.ops {
                if let crate::sheets::ops::Op::Join { file, .. } = op {
                    v.push(file.clone());
                }
            }
            v
        }
        Step::Query(q) => q.file.iter().chain(q.workbook.iter()).cloned().collect(),
        Step::Fill(j) => vec![j.source.clone(), j.target.file.clone().or(j.target.workbook.clone()).unwrap_or_default()],
        Step::Files(f) => f.sources.iter().cloned().chain(std::iter::once(f.to.clone())).collect(),
        Step::Send(_) => vec![],
    };
    v.iter_mut().for_each(|x| *x = x.to_lowercase());
    v
}

fn step(s: &Step, t: &Task, ask: &Asker, ui: &UiHandle) -> Result<String> {
    match s {
        Step::Sheet(p) => {
            let mut p = p.clone();
            p.file = p.file.map(|f| crate::sheets::newest_like(&f).unwrap_or(f));
            crate::sheets::work::run_saved_with(&p, &|w, place| ask.write(w, place))
        }
        Step::Query(q) => crate::sheets::work::run_query(q).map(|(_, log)| log),
        Step::Fill(j) => crate::sheets::run_fill_saved(j),
        Step::Files(f) => crate::copies::run_saved(f, &|rm, rep, place| ask.files(rm, rep, place)),
        Step::Send(send) => {
            let rule = t.rule.as_ref().context("this task sends but has no yes that covers it; set it up with automation")?;
            let args = fill(&send.arguments, chrono::Local::now());
            let now = recipients_of(&[&Send { arguments: args.clone(), ..send.clone() }]);
            if now != rule.recipients {
                bail!("the send would go to {} instead of {}, so nothing was sent", now.join(", "), rule.recipients.join(", "));
            }
            let speak = match ask {
                Asker::Background { speak, .. } => speak.clone(),
                Asker::InTask => handles().map(|h| h.1).context("Panoram isn't ready to send yet")?,
            };
            crate::door::standing_pass(&send.service, &send.tool, &args);
            let out = crate::connectors::run_tool("connector_call", &json!({ "service": send.service, "tool": send.tool, "arguments": args }), ui, &speak);
            crate::door::standing_revoke(&send.service, &send.tool, &args);
            let out = out?;
            if out.is_error {
                bail!("{} answered with an error: {}", send.service, out.text.chars().take(300).collect::<String>());
            }
            Ok(format!("sent {} to {} through {}", subject_of(&args).map(|x| format!("\u{201c}{x}\u{201d}")).unwrap_or_else(|| "the message".into()), rule.recipients.join(", "), send.service))
        }
    }
}

/// Fills `{date}`, `{weekday}` and `{month}` in every text of `v`.
fn fill(v: &Value, now: chrono::DateTime<chrono::Local>) -> Value {
    match v {
        Value::String(s) => Value::String(s.replace("{date}", &now.format("%Y-%m-%d").to_string()).replace("{weekday}", &now.format("%A").to_string()).replace("{month}", &now.format("%B %Y").to_string())),
        Value::Array(a) => Value::Array(a.iter().map(|x| fill(x, now)).collect()),
        Value::Object(o) => Value::Object(o.iter().map(|(k, x)| (k.clone(), fill(x, now))).collect()),
        other => other.clone(),
    }
}

// ---------- by voice ----------

/// Words around a saved task's name that still make the request only "run it".
const RUN_WORDS: &[&str] = &["do", "run", "start", "redo", "rerun", "repeat"];
const AROUND: &[&str] = &["pano", "piano", "please", "the", "my", "task", "again", "now", "for", "me", "can", "you", "could", "would", "hey", "okay", "ok"];

/// The saved task a request asks to run, when the request is only that: "do the weekly report",
/// "Pano, run weekly orders again". None for anything more, which goes to the router.
pub fn asked_by_voice(said: &str) -> Option<String> {
    let all = all();
    if all.is_empty() {
        return None;
    }
    let words: Vec<String> = said.to_lowercase().split(|c: char| !c.is_alphanumeric()).filter(|w| !w.is_empty()).map(str::to_string).collect();
    let verb = words.iter().position(|w| RUN_WORDS.contains(&w.as_str()))?;
    let rest: Vec<&str> = words.iter().enumerate().filter(|(i, w)| *i != verb && !AROUND.contains(&w.as_str())).map(|(_, w)| w.as_str()).collect();
    if words[..verb].iter().any(|w| !AROUND.contains(&w.as_str())) {
        return None;
    }
    let said_name = rest.join("-");
    all.into_iter().find(|t| {
        let name_words: Vec<String> = key(&t.name).split('-').filter(|w| !AROUND.contains(w)).map(str::to_string).collect();
        !name_words.is_empty() && name_words.join("-") == said_name
    }).map(|t| t.name)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn in_temp<T>(f: impl FnOnce(&Path) -> T) -> T {
        let d = std::env::temp_dir().join(format!("panoram-saved-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&d).unwrap();
        TEST_DIR.with(|t| *t.borrow_mut() = Some(d.clone()));
        let r = f(&d);
        TEST_DIR.with(|t| *t.borrow_mut() = None);
        let _ = std::fs::remove_dir_all(&d);
        r
    }

    fn files_step(from: &Path, to: &Path) -> Step {
        Step::Files(FilesPlan { sources: vec![from.display().to_string()], to: to.display().to_string(), mode: crate::copies::Move::Copy, checksum: false, replace: false })
    }

    #[test]
    fn saved_tasks_start_by_name_alone() {
        in_temp(|d| {
            store(&Task { name: "Weekly report".into(), steps: vec![files_step(d, d)], trigger: None, rule: None, last_file: None }).unwrap();
            assert_eq!(asked_by_voice("do the weekly report").as_deref(), Some("Weekly report"));
            assert_eq!(asked_by_voice("Pano, run the weekly report again please").as_deref(), Some("Weekly report"));
            assert_eq!(asked_by_voice("do the weekly report for Dana"), None, "anything more goes to the main model");
            assert_eq!(asked_by_voice("I'll do the weekly report later"), None);
            assert_eq!(asked_by_voice("weekly report"), None, "the name alone isn't asking to run it");
        });
    }

    #[test]
    fn a_saved_task_runs_its_steps_with_no_ai_and_stops_at_a_surprise() {
        in_temp(|d| {
            let src = d.join("in");
            std::fs::create_dir_all(&src).unwrap();
            std::fs::write(src.join("a.csv"), "1").unwrap();
            let t = Task { name: "Back up".into(), steps: vec![files_step(&src.join("a.csv"), &d.join("out")), files_step(&src.join("missing.csv"), &d.join("out"))], trigger: None, rule: None, last_file: None };
            let ui = UiHandle::new(eframe::egui::Context::default());
            let r = run(&t, &Asker::InTask, &ui);
            assert!(d.join("out").join("a.csv").exists());
            assert!(r.stopped.as_deref().is_some_and(|s| s.contains("doesn't exist")), "{r:?}");
            assert!(r.text("Back up").starts_with("Back up stopped:"));
        });
    }

    #[test]
    fn steps_on_different_files_run_side_by_side_and_sends_wait() {
        let a = files_step(Path::new("a"), Path::new("x"));
        let b = files_step(Path::new("b"), Path::new("y"));
        let c = files_step(Path::new("a"), Path::new("z"));
        let send = Step::Send(Send { service: "Gmail".into(), tool: "send".into(), arguments: json!({}) });
        assert_eq!(batches(&[a.clone(), b.clone(), c, send, a, b]), vec![vec![0, 1], vec![2], vec![3], vec![4, 5]]);
    }

    #[test]
    fn an_automation_sends_only_what_its_yes_named() {
        in_temp(|d| {
            let send = Send { service: "Gmail".into(), tool: "send_message".into(), arguments: json!({ "to": "Dana@x.com", "subject": "Weekly report {date}", "body": "Attached." }) };
            let tr = Trigger::Time { at: "09:00".into(), days: vec!["mon".into()] };
            let asked = Mutex::new(String::new());
            let no = |q: &str, _: &str| -> Result<()> {
                *asked.lock().unwrap() = q.to_string();
                bail!("no")
            };
            assert!(automate("Weekly mail", vec![Step::Send(send.clone())], tr.clone(), &no).is_err());
            assert_eq!(*asked.lock().unwrap(), "Should I send \u{201c}Weekly report {date}\u{201d} to dana@x.com through Gmail on Mondays at 09:00, without asking each time?");
            assert!(find("Weekly mail").is_none(), "a no saves nothing");
            let yes = |_: &str, _: &str| -> Result<()> { Ok(()) };
            automate("Weekly mail", vec![Step::Send(send.clone())], tr.clone(), &yes).unwrap();
            let mut t = find("Weekly mail").unwrap();
            assert_eq!(t.rule.as_ref().unwrap().recipients, vec!["dana@x.com"]);
            // Someone changes the recipient in the file: the run stops before sending.
            t.steps = vec![Step::Send(Send { arguments: json!({ "to": "eve@x.com", "subject": "Weekly report {date}", "body": "Attached." }), ..send })];
            let r = run(&t, &Asker::InTask, &UiHandle::new(eframe::egui::Context::default()));
            assert!(r.stopped.unwrap().contains("nothing was sent"));
            let _ = d;
        });
    }

    #[test]
    fn times_come_round() {
        let now = chrono::Local::now().date_naive().and_hms_opt(8, 0, 0).unwrap().and_local_timezone(chrono::Local).earliest().unwrap();
        let t = Trigger::Time { at: "09:30".into(), days: vec![] };
        assert_eq!(next_time(&t, now).unwrap().time(), NaiveTime::from_hms_opt(9, 30, 0).unwrap());
        let later = now.with_hour(10).unwrap();
        assert_eq!(next_time(&t, later).unwrap().date_naive(), later.date_naive() + chrono::Duration::days(1));
        assert_eq!(when(&Trigger::Time { at: "17:00".into(), days: vec!["mon".into(), "wed".into(), "fri".into()] }), "on Mondays, Wednesdays and Fridays at 17:00");
        assert!(check_trigger(&Trigger::Time { at: "9am".into(), days: vec![] }).is_err());
    }
}

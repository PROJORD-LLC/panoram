//! Who did each step: the person, or Pano acting for a model, a learned skill or a rule.
//!
//! The Training Program records the keys and mouse while Panoram is awake, and Panoram's own
//! hands use the same keyboard and mouse. So every input Panoram sends is stamped at the source,
//! and every recorded frame says who acted:
//!
//! - `person`: the person at the computer (any input that isn't Panoram's);
//! - `pano:<provider>:<model>`: Panoram acting for an AI model, with the company that made it:
//!   `anthropic`, `openai`, `google`, `openrouter:<company>`, `projord` (a Projord model) or
//!   `local` (a model running on this computer), then the model's id;
//! - `pano:skill:<program>`: one of Panoram's own learned models playing a program;
//! - `pano:rule`: Panoram on its own, with no model (direct commands, its own checks).
//!
//! Anthropic's, OpenAI's and Google's terms don't allow their models' outputs (the clicks and
//! keys they chose included) to train a competing model, so the trainer leaves those steps out
//! (projord-ai/training/pano_train/actors.py), also when they came through OpenRouter or Projord's relay.
//! Steps by Projord's own models and open models on this computer are kept: with how each request
//! ended, they're what Projord's model learns from.
//!
//! How Panoram's input is told apart from the person's:
//! - Windows: every key and mouse event Panoram sends carries [`STAMP`] in its extra info
//!   (`dwExtraInfo`), which raw input hands back to the recorder. Other programs' injected input
//!   doesn't carry it, so it isn't mistaken for Pano's.
//! - macOS: the same stamp, as the event source's user data (`EVENT_SOURCE_USER_DATA`).
//! - Linux (XTest, uinput, Wayland) can't carry a stamp: [`sending`] is the side channel, marking
//!   when Panoram is sending, and injected input then is Pano's.
//! - Input with no stamp (Windows pen and touch injection, posted scroll messages): the same side
//!   channel, for injected input only, so the person's own hardware input always counts as theirs.
//!
//! Requests and their outcomes are kept here too ([`task_begin`], [`task_end`]), so each clip's
//! metadata can say what was asked, when Pano worked on it and how it ended.

use serde::Serialize;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Mutex;
use std::time::{Duration, Instant};

/// Panoram's own mark on the input it sends ("PANO"). 32 bits: raw input keeps only those.
pub const STAMP: u32 = 0x5041_4E4F;
pub const PERSON: &str = "person";
pub const RULE: &str = "pano:rule";
/// Version of the actor fields in recordings: clips without it can't tell the person from Pano.
pub const VERSION: u32 = 1;
/// Injected input without a stamp counts as Pano's for this long after Panoram last sent some.
const SIDE_CHANNEL: Duration = Duration::from_millis(250);
/// After Pano was stopped, taken over or told no, the person's input this soon after is a
/// correction: what Pano should have done.
pub const CORRECTION_WINDOW: Duration = Duration::from_secs(30);
/// Tasks are kept this long after they end (a clip is at most ten minutes).
const KEEP_TASKS: Duration = Duration::from_secs(30 * 60);

/// Enigo's settings with Panoram's stamp on every event it sends.
pub fn enigo_settings() -> enigo::Settings {
    enigo::Settings {
        windows_dw_extra_info: Some(STAMP as usize),
        event_source_user_data: Some(STAMP as i64),
        ..Default::default()
    }
}

/// Who Panoram is acting for right now: a stack, innermost last (a task's model, then a learned
/// skill it hands over to).
static ACTING: Mutex<Vec<(u64, String)>> = Mutex::new(Vec::new());
static NEXT: AtomicU64 = AtomicU64::new(1);

/// While held, Panoram's input is `actor`'s.
pub struct Acting(u64);

pub fn acting(actor: impl Into<String>) -> Acting {
    let id = NEXT.fetch_add(1, Ordering::Relaxed);
    if let Ok(mut a) = ACTING.lock() {
        a.push((id, actor.into()));
    }
    Acting(id)
}

impl Acting {
    /// The model changed partway (a stronger one took over, or another company's): the same
    /// scope, a new actor.
    pub fn set(&self, actor: impl Into<String>) {
        let actor = actor.into();
        if let Ok(mut a) = ACTING.lock() {
            if let Some(e) = a.iter_mut().find(|(i, _)| *i == self.0) {
                e.1 = actor.clone();
            }
        }
        if let Some(t) = running_task() {
            note_task_actor(t, &actor);
        }
    }
}

impl Drop for Acting {
    fn drop(&mut self) {
        if let Ok(mut a) = ACTING.lock() {
            a.retain(|(i, _)| *i != self.0);
        }
    }
}

/// Who Panoram is acting for, if anyone.
pub fn current() -> Option<String> {
    ACTING.lock().ok()?.last().map(|(_, a)| a.clone())
}

/// When Panoram last sent input, in ms since START (0: never), and whether it's sending now.
static LAST_SENT: AtomicU64 = AtomicU64::new(0);
static SENDING: AtomicU64 = AtomicU64::new(0);
static START: Mutex<Option<Instant>> = Mutex::new(None);

fn now_ms() -> u64 {
    let Ok(mut s) = START.lock() else { return 0 };
    s.get_or_insert_with(Instant::now).elapsed().as_millis() as u64 + 1
}

/// Marks Panoram sending input, for as long as it's held (the side channel).
pub struct Sending;

pub fn sending() -> Sending {
    crate::takeover::hands_used();
    SENDING.fetch_add(1, Ordering::SeqCst);
    LAST_SENT.store(now_ms(), Ordering::SeqCst);
    Sending
}

impl Drop for Sending {
    fn drop(&mut self) {
        LAST_SENT.store(now_ms(), Ordering::SeqCst);
        SENDING.fetch_sub(1, Ordering::SeqCst);
    }
}

/// Panoram is sending input now, or did a moment ago.
pub fn sent_recently() -> bool {
    if SENDING.load(Ordering::SeqCst) > 0 {
        return true;
    }
    let last = LAST_SENT.load(Ordering::SeqCst);
    last != 0 && now_ms().saturating_sub(last) <= SIDE_CHANNEL.as_millis() as u64
}

/// Who made one input event. `stamp`: the event's extra info (0 when there's none). `injected`:
/// a program sent it, not a keyboard or mouse.
pub fn classify(stamp: u32, injected: bool) -> String {
    classify_with(stamp, injected, sent_recently(), current())
}

fn classify_with(stamp: u32, injected: bool, recently: bool, current: Option<String>) -> String {
    if stamp == STAMP {
        return current.unwrap_or_else(|| RULE.to_string());
    }
    if injected && recently {
        return current.unwrap_or_else(|| RULE.to_string());
    }
    PERSON.to_string()
}

/// The actor for a model Panoram acts for. `projord`: through Projord's relay, which serves
/// other companies' models; the company that made the model is what counts.
pub fn for_model(provider: crate::config::Provider, model: &str) -> String {
    use crate::config::Provider;
    let model = model.trim();
    match provider {
        Provider::Anthropic => format!("pano:anthropic:{model}"),
        Provider::OpenAI => format!("pano:openai:{model}"),
        Provider::Gemini => format!("pano:google:{model}"),
        Provider::Local => format!("pano:local:{model}"),
        // Projord's own models (projord-lite, -standard, -max), through the relay.
        Provider::Projord => format!("pano:projord:{model}"),
        Provider::OpenRouter => {
            // "anthropic/claude-sonnet-4.5": the company, then its model.
            let (company, name) = model.split_once('/').unwrap_or(("unknown", model));
            let company = match company.to_lowercase().as_str() {
                "google" | "google-ai" | "gemini" => "google".to_string(),
                "openai" => "openai".to_string(),
                "anthropic" => "anthropic".to_string(),
                c => c.to_string(),
            };
            format!("pano:openrouter:{company}:{name}")
        }
    }
}

/// The actor for a session's settings.
pub fn for_settings(s: &crate::config::RunSettings) -> String {
    for_model(s.provider, &s.agent_model)
}

/// The actor for one of Panoram's learned models.
pub fn for_skill(program: &str) -> String {
    format!("pano:skill:{}", crate::skill::slug(program))
}

/// Whether training leaves this actor's steps out by default: Anthropic's, OpenAI's or Google's
/// models (directly, through Projord's relay or through OpenRouter), and Pano's input whose model
/// isn't known. The same rule as projord-ai/training/pano_train/actors.py.
pub fn restricted(actor: &str) -> bool {
    const COMPANIES: [&str; 3] = ["anthropic", "openai", "google"];
    let parts: Vec<&str> = actor.split(':').collect();
    match parts.as_slice() {
        ["person"] => false,
        ["pano", "rule"] => false,
        ["pano", "skill", ..] => false,
        // Projord's own and open models on this computer are kept: Projord's own attempts, with
        // how they turned out. One that names another company's model is that company's.
        ["pano", "local" | "projord", model, ..] => names_restricted_model(model),
        ["pano", "openrouter", company, ..] => COMPANIES.contains(company) || *company == "unknown",
        ["pano", company, ..] => COMPANIES.contains(company) || *company == "unknown",
        _ => true,
    }
}

/// A model id from Anthropic, OpenAI or Google, by its name (a relay request filed under the
/// wrong company still counts as theirs).
fn names_restricted_model(model: &str) -> bool {
    let m = model.to_lowercase();
    ["claude", "gpt-", "gemini", "anthropic", "openai", "google"].iter().any(|p| m.starts_with(p))
}

/// One request: what was asked, who acted on it, and how it ended.
#[derive(Clone, Serialize, Debug)]
pub struct Task {
    pub id: u64,
    pub request: String,
    /// Every actor that acted on it, in order (a fast model, then a stronger one).
    pub actors: Vec<String>,
    pub started_unix_ms: i64,
    pub ended_unix_ms: Option<i64>,
    /// done, repeated, autoplayed, stopped (the person said stop), taken_over (the person used
    /// the keyboard or mouse), interrupted (a new request replaced it), error, too_many_steps,
    /// out_of_usage.
    pub outcome: Option<String>,
    /// Actions Pano held for a yes, and the person said no (or didn't answer).
    pub said_no: u32,
    /// Undo presses Pano made itself.
    pub pano_undos: u32,
    /// The person pressed undo soon after.
    pub person_undid: bool,
    /// The person used the keyboard or mouse soon after Pano was stopped, taken over or told no:
    /// they redid it themselves (those frames are marked "correction").
    pub person_redid: bool,
    /// Signs from the system (stop_signs.rs: an error box, a crash, a dangerous site, an
    /// administrator prompt...), with when. Kept beside `steps` until recordings with steps are
    /// the only ones the trainer reads; then removed.
    pub signs: Vec<Sign>,
    /// Pano's keyboard and mouse steps in this request, each with the signs seen after it: the one
    /// record per step the trainer scores (projord-ai training_program.py).
    pub steps: Vec<Step>,
    #[serde(skip)]
    ended: Option<Instant>,
}

static TASKS: Mutex<Vec<Task>> = Mutex::new(Vec::new());
static RUNNING: AtomicU64 = AtomicU64::new(0);

fn unix_ms() -> i64 {
    chrono::Utc::now().timestamp_millis()
}

/// A request starts. Returns its id.
pub fn task_begin(request: &str, actor: Option<&str>) -> u64 {
    let id = NEXT.fetch_add(1, Ordering::Relaxed);
    if let Ok(mut t) = TASKS.lock() {
        t.retain(|t| t.ended.is_none_or(|e| e.elapsed() < KEEP_TASKS));
        t.push(Task {
            id,
            request: request.trim().chars().take(500).collect(),
            actors: actor.map(|a| vec![a.to_string()]).unwrap_or_default(),
            started_unix_ms: unix_ms(),
            ended_unix_ms: None,
            outcome: None,
            said_no: 0,
            pano_undos: 0,
            person_undid: false,
            person_redid: false,
            signs: Vec::new(),
            steps: Vec::new(),
            ended: None,
        });
    }
    RUNNING.store(id, Ordering::SeqCst);
    crate::hotkey::task_started();
    id
}

fn with_task(id: u64, f: impl FnOnce(&mut Task)) {
    if let Ok(mut t) = TASKS.lock() {
        if let Some(t) = t.iter_mut().find(|t| t.id == id) {
            f(t);
        }
    }
}

pub fn note_task_actor(id: u64, actor: &str) {
    with_task(id, |t| {
        if !t.actors.iter().any(|a| a == actor) {
            t.actors.push(actor.to_string());
        }
    });
}

/// The request being worked on now, if any.
pub fn running_task() -> Option<u64> {
    Some(RUNNING.load(Ordering::SeqCst)).filter(|i| *i != 0)
}

/// A request ended, and how.
pub fn task_end(id: u64, outcome: &str) {
    with_task(id, |t| {
        t.ended_unix_ms = Some(unix_ms());
        t.ended = Some(Instant::now());
        t.outcome = Some(outcome.to_string());
    });
    let _ = RUNNING.compare_exchange(id, 0, Ordering::SeqCst, Ordering::SeqCst);
}

/// A sign from the system, after one of Pano's steps (stop_signs::KINDS).
#[derive(Clone, Serialize, Debug)]
pub struct Sign {
    pub kind: &'static str,
    pub at_unix_ms: i64,
    /// The step it came after ([`Step::id`]), if Pano had taken one in this request.
    pub step: Option<u32>,
}

/// One of Pano's keyboard or mouse steps, and what the system showed after it.
#[derive(Clone, Serialize, Debug)]
pub struct Step {
    /// 1, 2, 3... within the request.
    pub id: u32,
    /// When the step was sent. Its screenshot is the recording's last frame before this (the
    /// screen Pano chose it on); the trainer turns that into the step's picture.
    pub at_unix_ms: i64,
    /// The signs after it, before Pano's next step.
    pub signs: Vec<Sign>,
    /// Room for a person's later "did this go wrong?" label (Gate); none is set yet.
    pub label: Option<String>,
}

/// Pano sent a keyboard or mouse step for the running request.
pub fn note_step() {
    let Some(id) = running_task() else { return };
    with_task(id, |t| {
        if t.steps.len() < 500 {
            let n = t.steps.len() as u32 + 1;
            t.steps.push(Step { id: n, at_unix_ms: unix_ms(), signs: Vec::new(), label: None });
        }
    });
}

/// A sign from the system (stop_signs::KINDS), noted on the request and on its last step.
pub fn note_sign(id: u64, kind: &'static str) {
    debug_assert!(crate::stop_signs::KINDS.contains(&kind));
    with_task(id, |t| {
        let step = t.steps.last().map(|s| s.id);
        let sign = Sign { kind, at_unix_ms: unix_ms(), step };
        if let Some(s) = t.steps.last_mut().filter(|s| s.signs.len() < 20) {
            s.signs.push(sign.clone());
        }
        if t.signs.len() < 50 {
            t.signs.push(sign);
        }
    });
}

/// The person said no to an action Pano held for their yes.
pub fn note_said_no() {
    if let Some(id) = running_task() {
        with_task(id, |t| t.said_no += 1);
    }
}

/// Pano pressed undo.
pub fn note_pano_undo() {
    if let Some(id) = running_task() {
        with_task(id, |t| t.pano_undos += 1);
    }
}

/// A step Panoram did by rule, with no model (a direct command): recorded as a request of its own.
pub fn rule_step(request: &str, outcome: &str) {
    let id = task_begin(request, Some(RULE));
    task_end(id, outcome);
}

/// The last request, if it ended within CORRECTION_WINDOW in a way that the person's next input
/// corrects: stopped, taken over, replaced, failed, or told no.
pub fn correcting() -> Option<u64> {
    if running_task().is_some() {
        return None;
    }
    let t = TASKS.lock().ok()?;
    let last = t.iter().rev().find(|t| t.ended.is_some())?;
    let corrects = matches!(last.outcome.as_deref(), Some("stopped" | "taken_over" | "interrupted" | "error" | "too_many_steps"))
        || last.said_no > 0
        || last.person_undid;
    (corrects && last.ended.is_some_and(|e| e.elapsed() < CORRECTION_WINDOW)).then_some(last.id)
}

/// The person acted right after Pano (frames by the person): noted on the last request.
/// `undo`: they pressed undo.
pub fn person_acted(undo: bool) {
    if running_task().is_some() {
        return;
    }
    let Ok(mut t) = TASKS.lock() else { return };
    let Some(last) = t.iter_mut().rev().find(|t| t.ended.is_some()) else { return };
    if !last.ended.is_some_and(|e| e.elapsed() < CORRECTION_WINDOW) {
        return;
    }
    if undo {
        last.person_undid = true;
    }
    let corrects = matches!(last.outcome.as_deref(), Some("stopped" | "taken_over" | "interrupted" | "error" | "too_many_steps"))
        || last.said_no > 0
        || last.person_undid;
    if corrects {
        last.person_redid = true;
    }
}

/// The requests that overlap a clip's time (unix ms), for its metadata.
pub fn tasks_between(from_ms: i64, to_ms: i64) -> Vec<Task> {
    let Ok(t) = TASKS.lock() else { return vec![] };
    t.iter()
        .filter(|t| t.started_unix_ms <= to_ms && t.ended_unix_ms.is_none_or(|e| e + CORRECTION_WINDOW.as_millis() as i64 >= from_ms))
        .cloned()
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::Provider;

    #[test]
    fn names_actors() {
        assert_eq!(for_model(Provider::Anthropic, "claude-sonnet-5-5"), "pano:anthropic:claude-sonnet-5-5");
        assert_eq!(for_model(Provider::OpenAI, "gpt-6-luna"), "pano:openai:gpt-6-luna");
        assert_eq!(for_model(Provider::Gemini, "gemini-3.8-flash"), "pano:google:gemini-3.8-flash");
        assert_eq!(for_model(Provider::Local, "open-model-4b"), "pano:local:open-model-4b");
        assert_eq!(for_model(Provider::OpenRouter, "anthropic/claude-sonnet-4.5"), "pano:openrouter:anthropic:claude-sonnet-4.5");
        assert_eq!(for_model(Provider::OpenRouter, "google/gemini-2.5-pro"), "pano:openrouter:google:gemini-2.5-pro");
        assert_eq!(for_model(Provider::OpenRouter, "open-model/open-model-vl"), "pano:openrouter:open-model:open-model-vl");
        assert_eq!(for_model(Provider::Projord, crate::projord::OWN_MODEL), format!("pano:projord:{}", crate::projord::OWN_MODEL));
        assert!(!restricted(&for_model(Provider::Projord, crate::projord::OWN_MODEL)));
        assert_eq!(for_skill("Minecraft"), "pano:skill:minecraft");
    }

    #[test]
    fn restricted_actors() {
        for a in ["pano:anthropic:claude-sonnet-5-5", "pano:openai:gpt-6-luna", "pano:google:gemini-3.8-flash",
            "pano:openrouter:anthropic:claude", "pano:openrouter:google:gemini", "pano:unknown", "mixed", ""]
        {
            assert!(restricted(a), "{a}");
        }
        for a in ["person", "pano:rule", "pano:skill:minecraft", "pano:local:open-model-4b", "pano:projord:pano-1", "pano:openrouter:open-model:open-model-vl"] {
            assert!(!restricted(a), "{a}");
        }
        // A "projord" actor naming another company's model is that company's.
        assert!(restricted("pano:projord:claude-sonnet-5-5"));
        assert!(restricted("pano:projord:gpt-6-luna"));
    }

    /// Projord's relay serves other companies' models: a task on it is filed under the company
    /// whose model chose the steps, never under Projord.
    #[test]
    fn relay_requests_name_the_company() {
        let relay = |provider: Provider, model: &str| crate::config::RunSettings {
            provider,
            api_key: String::new(),
            base_url: String::new(),
            agent_model: model.to_string(),
            fast_model: None,
            router_model: String::new(),
            projord: true,
            simple_local: None,
        };
        let claude = for_settings(&relay(Provider::Anthropic, "claude-haiku-5-5"));
        let gpt = for_settings(&relay(Provider::OpenAI, crate::projord::LUNA));
        let gemini = for_settings(&relay(Provider::Gemini, "gemini-3.8-flash"));
        assert_eq!(claude, "pano:anthropic:claude-haiku-5-5");
        assert_eq!(gpt, "pano:openai:gpt-6-luna");
        assert_eq!(gemini, "pano:google:gemini-3.8-flash");
        assert!(restricted(&claude) && restricted(&gpt) && restricted(&gemini));
        // Every model on the relay's routes today is another company's: all left out.
        for (_, routes) in crate::projord::ROUTES {
            for r in routes {
                let a = for_settings(&relay(r.provider, r.model));
                assert!(!a.starts_with("pano:projord:") && restricted(&a), "{a}");
            }
        }
        // The free model on this computer is kept.
        let mut local = relay(Provider::Local, crate::free_model::ALIAS);
        local.projord = false;
        assert!(!restricted(&for_settings(&local)));
    }

    #[test]
    fn tells_pano_from_the_person() {
        let model = Some("pano:openai:gpt-6-luna".to_string());
        // Stamped: Pano's, for whoever it acts for (its own rule when nobody).
        assert_eq!(classify_with(STAMP, true, false, model.clone()), "pano:openai:gpt-6-luna");
        assert_eq!(classify_with(STAMP, true, false, None), RULE);
        // Another program's injected input, while Pano isn't sending: the person's (a remote tool).
        assert_eq!(classify_with(100, true, false, model.clone()), PERSON);
        // Injected with no stamp while Pano sends (pen, touch): Pano's.
        assert_eq!(classify_with(0, true, true, model.clone()), "pano:openai:gpt-6-luna");
        // A real keyboard or mouse is always the person, even while Pano sends.
        assert_eq!(classify_with(0, false, true, model), PERSON);
    }

    #[test]
    fn scopes_nest_and_end() {
        let outer = acting("pano:openai:gpt-6-luna");
        {
            let _inner = acting("pano:skill:minecraft");
            assert_eq!(current().as_deref(), Some("pano:skill:minecraft"));
        }
        assert_eq!(current().as_deref(), Some("pano:openai:gpt-6-luna"));
        outer.set("pano:anthropic:claude-haiku-5-5");
        assert_eq!(current().as_deref(), Some("pano:anthropic:claude-haiku-5-5"));
        drop(outer);
    }

    #[test]
    fn tasks_keep_request_and_outcome() {
        let id = task_begin("close the other tabs", Some("pano:openai:gpt-6-luna"));
        note_task_actor(id, "pano:anthropic:claude-haiku-5-5");
        note_said_no();
        task_end(id, "taken_over");
        assert_eq!(correcting(), Some(id));
        person_acted(true);
        let now = unix_ms();
        let t = tasks_between(now - 1000, now).into_iter().find(|t| t.id == id).expect("task");
        assert_eq!(t.request, "close the other tabs");
        assert_eq!(t.actors, vec!["pano:openai:gpt-6-luna", "pano:anthropic:claude-haiku-5-5"]);
        assert_eq!(t.outcome.as_deref(), Some("taken_over"));
        assert_eq!(t.said_no, 1);
        assert!(t.person_undid && t.person_redid);
    }
}

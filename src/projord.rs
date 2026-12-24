//! Projord's AI (plan part H): AI that Projord pays for, counted against the person's Projord
//! usage, for anyone signed in with no AI key or local model of their own (config.rs
//! `without_own_ai`); their own always wins and is never counted. It picks a model for each
//! request by how hard it is ([`Level`], [`ROUTES`], [`pick`]), and says which only when asked.
//!
//! - **The relay.** Requests go to accounts.projord.com/api/ai/<service>/... instead of the AI
//!   company, with the Projord sign-in in place of a key. The body and the answer are the
//!   service's own; only the address and the sign-in header change ([`relay`]). Gemini, Anthropic
//!   and OpenAI are carried, and Projord's own model ([`OWN_MODEL`], off until it's hosted and
//!   measured). Each answer carries what's left of the person's usage (the day's or the month's,
//!   whichever runs out first), which the bar's ring shows (overlay.rs).
//! - **Usage.** "How much usage do I have left?" asks accounts.projord.com/api/usage. Shown as a
//!   share of the day's or the month's limit, never in dollars (projord-accounts docs/USAGE.md);
//!   credit packs in credits.
//! - **Running out.** A task already started finishes its steps (each of its calls carries an
//!   `x-projord-task` id, [`task_scope`]). The next request gets one line saying when usage
//!   resets, offering the plans, the person's own key or a local model.
//! - **Plans.** "What plans are there?" and "how much is Pro?" are answered from Projord's own plan
//!   list, fetched live each time, so nothing about plans or prices is built into the app.

use crate::account::ACCOUNTS_URL; // gate: an import
use crate::config::{Provider, RunSettings};
use anyhow::{anyhow, Result};
use chrono::{DateTime, Datelike, TimeZone, Timelike, Utc};
use serde_json::Value;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::Mutex;
use std::time::Duration;

// --- Which AI answers -----------------------------------------------------------------------------

/// How hard a request is. Projord's AI picks the model for each (owner, Dec 20, 2026): simple
/// ones on the model on this computer when one is installed, everyday ones on a fast model, hard
/// ones on the strongest, from any AI company. A request that gets stuck steps up a level; one
/// whose company is down, slow, rate-limited or erroring moves to the next model in its level's
/// list, at another company.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Level {
    /// Understanding what was said (the router) and other short, text-only steps.
    Simple,
    /// Quick commands and questions.
    Everyday,
    /// Tasks of several steps or judgement, and anything an everyday model got stuck on.
    Hard,
}

impl Level {
    /// The next level up, for a request that got stuck.
    pub fn step_up(self) -> Option<Level> {
        match self {
            Level::Simple => Some(Level::Everyday),
            Level::Everyday => Some(Level::Hard),
            Level::Hard => None,
        }
    }
}

/// A model through the relay.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Route {
    pub provider: Provider,
    pub model: &'static str,
}

const fn r(provider: Provider, model: &'static str) -> Route {
    Route { provider, model }
}

/// Each level's models, best first, at more than one company so one being down never stops
/// Pano: the one table to change as the models are measured. From 80 offline tasks (branch
/// task-set, Dec 2026): GPT-6 Luna was best or tied at every level and the cheapest (78/80).
/// Sonnet 5.5 was best only on simple tasks (33/33 to Luna's 31/33, both misses Luna stopping to
/// ask before a harmless action, retried on Sonnet: agent.rs), but broke the confirm rule on
/// hard ones, so Haiku 5.5 is hard's second. Gemini is last everywhere until its clicks, on a
/// 0-1000 grid, are read as such, and its key stops getting HTTP 429.
pub const ROUTES: [(Level, &[Route]); 3] = [
    (Level::Simple, &[r(Provider::OpenAI, LUNA), r(Provider::Anthropic, SONNET), r(Provider::Gemini, "gemini-3.8-flash")]),
    (Level::Everyday, &[r(Provider::OpenAI, LUNA), r(Provider::Anthropic, SONNET), r(Provider::Gemini, "gemini-3.8-flash")]),
    (Level::Hard, &[r(Provider::OpenAI, LUNA), r(Provider::Anthropic, "claude-haiku-5-5"), r(Provider::Gemini, "gemini-3.8-flash")]),
];

pub const LUNA: &str = "gpt-6-luna";
pub const SONNET: &str = "claude-sonnet-5-5";

/// Projord's own model, as Panoram asks for it: open-weight vision models Projord hosts, through
/// the relay's `/api/ai/projord/` route (projord-accounts docs/PROJORD-MODEL.md). They speak the
/// OpenAI Chat Completions format, as a model on this computer does. Projord serves three
/// (projord-lite, projord-standard and projord-max, least to most complex); asked for
/// `projord-auto`, its server decides which answers each request, from the request and the
/// [`Hint`] sent with it. The reply names the one that answered ([`answered`]).
pub const OWN_MODEL: &str = "projord-auto";

/// Which of Projord's models answered a reply from its route: the relay's `x-projord-model`
/// header (put in the reply's `model` by llm.rs `post_json`), else the reply's own `model`. None
/// when it names none, or only the name asked for.
pub fn answered(v: &Value) -> Option<String> {
    let m = v["model"].as_str()?.trim();
    (m.starts_with("projord-") && m != OWN_MODEL).then(|| m.to_string())
}

/// What Panoram tells Projord's server about a request on its own model, for the server's choice
/// of which of its models answers: sent as `"projord": {"effort", "stuck", "step"}` in the body
/// (llm.rs `local_extras`). Everything but a task's steps is quick, step 0.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Hint {
    /// The task is on the hard level (agent.rs: what the router and gate decided wasn't a quick
    /// command, or a quick one that stepped up); otherwise quick.
    pub complex: bool,
    /// How many steps in a row the task has failed or changed nothing on the screen.
    pub stuck: u32,
    /// The step this request decides, from 1; 0 outside a task.
    pub step: u32,
}

impl Hint {
    pub fn json(self) -> Value {
        serde_json::json!({ "effort": if self.complex { "complex" } else { "quick" }, "stuck": self.stuck, "step": self.step })
    }
}

thread_local! {
    static HINT: std::cell::Cell<Hint> = const { std::cell::Cell::new(Hint { complex: false, stuck: 0, step: 0 }) };
}

/// This thread's [`Hint`] for its next request on Projord's own model.
pub fn hint() -> Hint {
    HINT.with(|h| h.get())
}

/// Where this thread's task is: the step its next request decides (from 1), and how many steps in
/// a row have failed or changed nothing.
pub fn set_task_progress(step: u32, stuck: u32) {
    HINT.with(|h| h.set(Hint { step, stuck, ..h.get() }));
}

/// Whether Projord's own model is one of the models ([`set_own_model`], from
/// `Config::projord_model_off`). On from launch: the router picks it when it's the best choice.
static OWN_MODEL_ON: AtomicBool = AtomicBool::new(true);

/// Turns Projord's own model on or off as a candidate (when Panoram starts).
pub fn set_own_model(on: bool) {
    OWN_MODEL_ON.store(on, Ordering::Relaxed);
}

/// Where Projord's own model goes in a level's list: by measurement, like every other model
/// (owner, Dec 21, 2026: picked when it's the best). projord-ai's training loop measures it beside
/// the other models on the task set after each change to it (cloud/projord-model/compare_routes.py)
/// and gives Projord's server the model it goes before at each level, which Panoram reads
/// ([`start_places`]). Until that's read, or when the model it names isn't in `base`, it comes
/// after them all: the next model when they fail. Hard tasks too (owner, Dec 22, 2026): Projord's
/// server picks which of its models answers, and the hint tells it the step is complex. Questions
/// that search the web never get it ([`question_chain`]): it can't search the web.
fn own_model_place(level: Level, base: &[Route]) -> Option<usize> {
    let places = PLACES.lock().ok()?;
    Some(place_before(places[level_index(level)].as_deref(), base))
}

/// Where a model goes in `base` to come just before `before`: after them all when `before` is None
/// or not in it.
fn place_before(before: Option<&str>, base: &[Route]) -> usize {
    before.and_then(|m| base.iter().position(|r| r.model == m)).unwrap_or(usize::MAX)
}

/// The model Projord's own model goes before at each level ([`Level`] order), from
/// `GET /api/projord-model/place`; None: after them all.
static PLACES: Mutex<[Option<String>; 3]> = Mutex::new([None, None, None]);

/// The share of a level's tasks where Projord's own model goes first whatever its place (owner,
/// Dec 24, 2026: "sometimes Projord AI is randomly picked over the others, like an A/B test"), from
/// the same answer's `explore`; 0 until it's read. Only for Training Program members ([`explores`]).
static EXPLORE: Mutex<[f32; 3]> = Mutex::new([0.0; 3]);
/// The most any level's share may be, whatever the server says.
const MOST_EXPLORE: f32 = 0.5;

fn level_index(level: Level) -> usize {
    match level {
        Level::Simple => 0,
        Level::Everyday => 1,
        Level::Hard => 2,
    }
}

/// The name each level goes by in Projord's server and projord-ai.
pub fn level_name(level: Level) -> &'static str {
    match level {
        Level::Simple => "simple",
        Level::Everyday => "everyday",
        Level::Hard => "hard",
    }
}

const LEVELS: [Level; 3] = [Level::Simple, Level::Everyday, Level::Hard];

/// What `GET /api/projord-model/place` says: `{"levels": {"simple": {"before": "<model>" or
/// null}, ...}, "refresh_s": N}`, as (each level's model to go before, seconds until asking again).
/// None when it isn't that shape. A level it doesn't name stays after them all.
fn parse_places(v: &Value) -> Option<([Option<String>; 3], u64)> {
    let levels = v["levels"].as_object()?;
    let mut out: [Option<String>; 3] = [None, None, None];
    for level in LEVELS {
        let Some(l) = levels.get(level_name(level)) else { continue };
        out[level_index(level)] = match &l["before"] {
            Value::Null => None,
            Value::String(m) if !m.is_empty() && m.len() <= 100 => Some(m.clone()),
            _ => return None,
        };
    }
    // The server says how long its answer holds; kept between 5 minutes and a day.
    let refresh = v["refresh_s"].as_u64().unwrap_or(3600).clamp(300, 86_400);
    Some((out, refresh))
}

/// Each level's share of tasks where Projord's own model goes first (`levels.<level>.explore`, 0 to
/// [`MOST_EXPLORE`]); a level without one, or anything that isn't a number, is 0.
fn parse_explore(v: &Value) -> [f32; 3] {
    let mut out = [0.0; 3];
    for level in LEVELS {
        let share = v["levels"][level_name(level)]["explore"].as_f64().unwrap_or(0.0) as f32;
        out[level_index(level)] = if share.is_finite() { share.clamp(0.0, MOST_EXPLORE) } else { 0.0 };
    }
    out
}

/// Whether this task at `level` tries Projord's own model first: a Training Program member who
/// hasn't paused it (their tasks are what Projord AI learns from), Projord's own model on, and a
/// draw under the level's share. The rest of the chain stays behind it, so when it doesn't answer
/// the task goes on with the usual models.
pub fn explores(level: Level) -> bool {
    let share = EXPLORE.lock().map(|e| e[level_index(level)]).unwrap_or(0.0);
    explores_with(share, OWN_MODEL_ON.load(Ordering::Relaxed), crate::tester::joined() && !crate::tester::paused(), draw())
}

fn explores_with(share: f32, own: bool, member: bool, draw: f32) -> bool {
    own && member && share > 0.0 && draw < share
}

/// A number from 0 to 1, from the system's random source.
fn draw() -> f32 {
    use ring::rand::SecureRandom;
    let mut b = [0u8; 4];
    if ring::rand::SystemRandom::new().fill(&mut b).is_err() {
        return 1.0; // no draw: never explores
    }
    u32::from_le_bytes(b) as f32 / u32::MAX as f32
}

/// [`chain`] with Projord's own model moved to the front: a task [`explores`] picked.
pub fn chain_exploring(level: Level) -> Vec<RunSettings> {
    let mut out = chain(level);
    if let Some(i) = out.iter().position(|s| s.provider == Provider::Projord) {
        let own = out.remove(i);
        out.insert(0, own);
    }
    out
}

/// Reads where Projord's own model goes ([`own_model_place`]) from Projord's server now and again
/// as long as Panoram runs, as often as the server's answer says. Until Projord has confirmed the
/// agreement nothing is asked (gate.rs), and the model stays after the others. Once per run.
pub fn start_places() {
    static STARTED: AtomicBool = AtomicBool::new(false);
    if STARTED.swap(true, Ordering::Relaxed) {
        return;
    }
    let _ = std::thread::Builder::new().name("projord place".into()).spawn(|| loop {
        let wait = match get("/api/projord-model/place", false).map(|v| (parse_places(&v), parse_explore(&v))) {
            Ok((Some((places, refresh)), explore)) => {
                if let Ok(mut p) = PLACES.lock() {
                    *p = places;
                }
                if let Ok(mut e) = EXPLORE.lock() {
                    *e = explore;
                }
                refresh
            }
            Ok((None, _)) => 3600,
            // Not confirmed yet, offline, or Projord unreachable: asked again soon.
            Err(_) => 300,
        };
        std::thread::sleep(Duration::from_secs(wait));
    });
}

/// `Panoram --dump-routes`: each level's models in order, without Projord's own, as
/// `{"levels": {"simple": [{"service": "openai", "model": "gpt-6-luna"}, ...], ...}}`. What
/// projord-ai's route comparison measures Projord's model against.
pub fn dump_routes() -> Value {
    let service = |p: Provider| match p {
        Provider::OpenAI => "openai",
        Provider::Anthropic => "anthropic",
        Provider::Gemini => "gemini",
        Provider::OpenRouter => "openrouter",
        Provider::Local => "local",
        Provider::Projord => "projord",
    };
    let mut levels = serde_json::Map::new();
    for (level, list) in ROUTES {
        let models: Vec<Value> = list.iter().map(|r| serde_json::json!({ "service": service(r.provider), "model": r.model })).collect();
        levels.insert(level_name(level).into(), Value::Array(models));
    }
    serde_json::json!({ "levels": levels })
}

/// A question's models: [`chain`] at its level, without Projord's own model when it searches the web.
pub fn question_chain(web: bool) -> Vec<RunSettings> {
    question_chain_with(web, OWN_MODEL_ON.load(Ordering::Relaxed))
}

/// [`question_chain`], with Projord's own model on or off.
pub fn question_chain_with(web: bool, own: bool) -> Vec<RunSettings> {
    let mut out = chain_with(question_level(web), own);
    if web {
        out.retain(|s| s.provider != Provider::Projord);
    }
    out
}

/// A level's models, best first, with Projord's own model in its place when `own` is on.
pub fn routes_with(level: Level, own: bool) -> Vec<Route> {
    let base = ROUTES.iter().find(|(l, _)| *l == level).map(|(_, r)| *r).unwrap_or(ROUTES[1].1);
    let mut list = base.to_vec();
    if let (true, Some(at)) = (own, own_model_place(level, base)) {
        list.insert(at.min(list.len()), r(Provider::Projord, OWN_MODEL));
    }
    list
}

/// Questions: everyday ones on the everyday models, and those that search the web on the hard
/// level's (measured the same way).
pub fn question_level(web: bool) -> Level {
    if web {
        Level::Hard
    } else {
        Level::Everyday
    }
}

/// A level's models, best first.
pub fn routes(level: Level) -> Vec<Route> {
    routes_with(level, OWN_MODEL_ON.load(Ordering::Relaxed))
}

/// A level's best model.
pub fn route(level: Level) -> Route {
    routes(level)[0]
}

/// Where a level's requests go first: the model on this computer for simple ones when one is
/// installed (never counted), else the relay (always counted).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Pick {
    Local,
    Relay(Route),
}

pub fn pick(level: Level, local_installed: bool) -> Pick {
    if level == Level::Simple && local_installed {
        Pick::Local
    } else {
        Pick::Relay(route(level))
    }
}

/// The settings for one relay model. Every slot names it, so each code path (router, question,
/// task) uses it whatever it asks for.
pub fn settings_for(r: Route) -> RunSettings {
    RunSettings {
        provider: r.provider,
        api_key: String::new(),
        base_url: String::new(),
        agent_model: r.model.to_string(),
        fast_model: Some(r.model.to_string()),
        router_model: r.model.to_string(),
        projord: true,
        simple_local: None,
    }
}

/// What to try for a request at `level`, in order: its models, then each level above's (the step
/// up when all of a level's fail), each model once.
pub fn chain(level: Level) -> Vec<RunSettings> {
    chain_with(level, OWN_MODEL_ON.load(Ordering::Relaxed))
}

/// [`chain`], with Projord's own model on or off.
pub fn chain_with(level: Level, own: bool) -> Vec<RunSettings> {
    let mut out: Vec<Route> = Vec::new();
    let mut at = Some(level);
    while let Some(l) = at {
        for r in routes_with(l, own) {
            if !out.contains(&r) {
                out.push(r);
            }
        }
        at = l.step_up();
    }
    out.into_iter().map(settings_for).collect()
}

/// Whether an error moves the request to the next model: anything from the company (down, slow,
/// rate-limited, an error, a model the relay doesn't carry) does; running out of usage or being
/// signed out doesn't, as every model would say the same.
pub fn fails_over(e: &anyhow::Error) -> bool {
    !is_out(e) && !crate::account::is_agreement_needed(e) && !e.chain().any(|c| c.to_string().starts_with(NOT_SIGNED_IN))
}

const NOT_SIGNED_IN: &str = "You're no longer signed in to your Projord account.";

/// How long a model may take to start answering (its first word, or for a reply that isn't
/// streamed, its answer) before the next model in the chain starts as well and whichever answers
/// first is kept: the one place to change these once the models' times are measured. Only for
/// producing text, never for a task step that acts on the computer.
pub const FIRST_WORD_SIMPLE: Duration = Duration::from_secs(3);
pub const FIRST_WORD_EVERYDAY: Duration = Duration::from_secs(4);
pub const FIRST_WORD_HARD: Duration = Duration::from_secs(8);

pub fn first_word_wait(level: Level) -> Duration {
    match level {
        Level::Simple => FIRST_WORD_SIMPLE,
        Level::Everyday => FIRST_WORD_EVERYDAY,
        Level::Hard => FIRST_WORD_HARD,
    }
}

// --- Their own AI first, Projord's behind it ---------------------------------------------------------
//
// Someone with their own AI key (or a model on this computer they chose) who is also signed in
// uses their own first, for everything: understanding, questions and tasks. Only when that
// service says the key is out of credit, quota or billing, or it's rate-limiting or not answering,
// do requests move to Projord's AI and its usage (owner, Dec 21, 2026). Pano says so once. Their
// own is tried again after [`KEY_RETRY`], and at the next start. Not signed in: nothing changes.

/// Why their own key stopped.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum KeyTrouble {
    /// Out of credit, quota or billing.
    OutOfCredit,
    /// Rate-limited, down, or not answering.
    NotAnswering,
}

/// Reads an error from their own service. None for anything else (a bad request, a wrong key).
pub fn key_trouble(e: &anyhow::Error) -> Option<KeyTrouble> {
    let text = format!("{e:#}");
    let lower = text.to_lowercase();
    let status = text.split("HTTP ").nth(1).and_then(|r| r.get(..3)).and_then(|c| c.parse::<u16>().ok());
    if lower.contains("insufficient_quota")
        || lower.contains("credit balance is too low")
        || lower.contains("resource_exhausted")
        || lower.contains("billing")
        || lower.contains("exceeded your current quota")
        || status == Some(402)
    {
        return Some(KeyTrouble::OutOfCredit);
    }
    match status {
        Some(429 | 500..=599) => Some(KeyTrouble::NotAnswering),
        None if lower.contains("network error") || lower.contains("timed out") || lower.contains("timeout") || lower.contains("stream") => {
            Some(KeyTrouble::NotAnswering)
        }
        _ => None,
    }
}

/// How long requests stay on Projord's AI before their own key is tried again.
pub const KEY_RETRY: Duration = Duration::from_secs(10 * 60);

static FALLBACK_UNTIL: Mutex<Option<std::time::Instant>> = Mutex::new(None);
static SWITCH_LINE: Mutex<Option<String>> = Mutex::new(None);
static SWITCH_SAID: AtomicBool = AtomicBool::new(false);

/// Whether these (their own) settings have Projord's AI behind them: they're signed in.
pub fn can_fall_back(s: &RunSettings) -> bool {
    !s.projord && crate::account::is_signed_in()
}

/// Whether requests on their own settings go to Projord's AI for now.
pub fn falling_back(s: &RunSettings) -> bool {
    can_fall_back(s) && FALLBACK_UNTIL.lock().ok().and_then(|g| *g).is_some_and(|t| std::time::Instant::now() < t)
}

/// At each start: their own AI first again, and the line may be said again.
pub fn reset_fallback() {
    if let Ok(mut g) = FALLBACK_UNTIL.lock() {
        *g = None;
    }
    SWITCH_SAID.store(false, Ordering::Relaxed);
}

/// Projord's AI in place of their own: the everyday model, keeping the model on this computer
/// for simple requests.
pub fn fallback_settings(s: &RunSettings) -> RunSettings {
    RunSettings { simple_local: s.simple_local.clone(), ..settings_for(route(Level::Everyday)) }
}

/// Said once, the first time requests move.
pub fn switch_line(p: Provider, t: KeyTrouble) -> String {
    let name = match p {
        Provider::Local => return "The model on this computer isn't answering, so I'm using your Projord usage for now.".to_string(),
        Provider::Gemini => "Google Gemini",
        p => p.label(),
    };
    match t {
        KeyTrouble::OutOfCredit => format!("Your {name} key is out of credit, so I'm using your Projord usage now."),
        KeyTrouble::NotAnswering => format!("{name} isn't answering right now, so I'm using your Projord usage for now."),
    }
}

/// When their own service's error means moving to Projord's AI (signed in, and the key is out or
/// not answering): notes it and returns true.
pub fn switch_to_projord(s: &RunSettings, e: &anyhow::Error) -> bool {
    let Some(t) = key_trouble(e).filter(|_| can_fall_back(s)) else { return false };
    crate::logs::append("projord", &format!("their own {} key: {t:?} ({e:#}); Projord's AI takes over", s.provider.label()));
    if let Ok(mut g) = FALLBACK_UNTIL.lock() {
        *g = Some(std::time::Instant::now() + KEY_RETRY);
    }
    if !SWITCH_SAID.swap(true, Ordering::Relaxed) {
        if let Ok(mut l) = SWITCH_LINE.lock() {
            *l = Some(switch_line(s.provider, t));
        }
    }
    true
}

/// The line about moving to Projord's AI, once, to say before the next answer.
pub fn take_switch_line() -> Option<String> {
    SWITCH_LINE.lock().ok().and_then(|mut l| l.take())
}

/// Runs `f` on their own settings, or on Projord's AI when their own is out or not answering and
/// they're signed in. A request that moves is sent again from the start; nothing from the
/// failed one was shown, said or kept (it failed before answering).
pub fn own_first<T>(s: &RunSettings, f: impl Fn(&RunSettings) -> Result<T>) -> Result<T> {
    if !can_fall_back(s) {
        return f(s);
    }
    if falling_back(s) {
        return f(&fallback_settings(s));
    }
    match f(s) {
        Err(e) if switch_to_projord(s, &e) => f(&fallback_settings(s)),
        r => r,
    }
}

/// How long a task step through the relay may take to answer before it counts as hung and the
/// next model at another company carries on from the screen (about 2 in 100 OpenAI requests hung
/// until the 240 s limit in the measurements). Safe in a task: nothing is done on the computer
/// until an answer is back, and the hung one's answer is never used.
pub const STEP_DEADLINE_EVERYDAY: Duration = Duration::from_secs(30);
pub const STEP_DEADLINE_HARD: Duration = Duration::from_secs(60);

thread_local! {
    static STEP_DEADLINE: std::cell::Cell<Option<Duration>> = const { std::cell::Cell::new(None) };
}

/// Sets the deadline for this thread's relay requests (a task's steps), or None.
/// The level also sets whether the task is complex for [`Hint`]; None ends the task's hint too.
pub fn set_step_deadline(level: Option<Level>) {
    let d = level.map(|l| if l == Level::Hard { STEP_DEADLINE_HARD } else { STEP_DEADLINE_EVERYDAY });
    STEP_DEADLINE.with(|c| c.set(d));
    HINT.with(|h| h.set(if level.is_some() { Hint { complex: level == Some(Level::Hard), ..h.get() } } else { Hint::default() }));
}

/// This thread's deadline for a relay request's answer to start, if any.
pub fn step_deadline() -> Option<Duration> {
    STEP_DEADLINE.with(|c| c.get())
}

/// [`failover`] for a text reply that isn't streamed, without long waits: when a model hasn't
/// answered within `wait`, the next starts as well and the first answer is kept (the other is
/// left to finish unheard). Never for anything that acts on the computer.
pub fn race<T: Send + 'static>(
    chain: &[RunSettings],
    wait: Duration,
    f: std::sync::Arc<dyn Fn(&RunSettings) -> Result<T> + Send + Sync>,
) -> Result<(usize, T)> {
    let (tx, rx) = crossbeam_channel::unbounded();
    let start = |i: usize| {
        let (tx, f, s) = (tx.clone(), f.clone(), chain[i].clone());
        let _ = std::thread::Builder::new().name("ai race".into()).spawn(move || {
            let _ = tx.send((i, f(&s)));
        });
    };
    let mut last = anyhow!("Projord's AI has no model for this");
    if chain.is_empty() {
        return Err(last);
    }
    start(0);
    let (mut next, mut running) = (1usize, 1usize);
    let mut hedge_at = std::time::Instant::now() + wait;
    loop {
        let timeout = if next < chain.len() { hedge_at.saturating_duration_since(std::time::Instant::now()) } else { Duration::from_secs(300) };
        match rx.recv_timeout(timeout) {
            Ok((i, Ok(v))) => return Ok((i, v)),
            Ok((i, Err(e))) => {
                running -= 1;
                if !fails_over(&e) {
                    return Err(e);
                }
                crate::logs::append("projord", &format!("{} didn't answer ({e:#}); trying the next model", chain[i].agent_model));
                last = e;
                if running == 0 {
                    if next >= chain.len() {
                        return Err(last);
                    }
                    start(next);
                    next += 1;
                    running += 1;
                    hedge_at = std::time::Instant::now() + wait;
                }
            }
            Err(_) if next < chain.len() => {
                crate::logs::append("projord", &format!("{} is slow to answer; starting {} as well", chain[next - 1].agent_model, chain[next].agent_model));
                start(next);
                next += 1;
                running += 1;
                hedge_at = std::time::Instant::now() + wait;
            }
            Err(_) => return Err(last),
        }
    }
}

/// Runs `f` on each of `chain`'s models in turn until one answers (see [`fails_over`]). Returns
/// which one answered, so a task keeps to it and its prompt cache holds. Says nothing about
/// switching: only the log notes it.
pub fn failover<T>(chain: &[RunSettings], mut f: impl FnMut(&RunSettings) -> Result<T>) -> Result<(usize, T)> {
    let mut last = anyhow!("Projord's AI has no model for this");
    for (i, s) in chain.iter().enumerate() {
        match f(s) {
            Ok(v) => return Ok((i, v)),
            Err(e) if fails_over(&e) && i + 1 < chain.len() => {
                crate::logs::append("projord", &format!("{} didn't answer ({e:#}); trying the next model", s.agent_model));
                last = e;
            }
            Err(e) => return Err(e),
        }
    }
    Err(last)
}

/// The plans page, where paying happens.
pub const PLANS_PAGE: &str = "https://accounts.projord.com/plans";
/// Pages Panoram opens from Projord's plan list start with this.
const ACCOUNTS_PAGES: &str = "https://accounts.projord.com/"; // gate: compares an address

/// The relay's address for a service and model: `/api/ai/<service>/...`, then that service's
/// own path. None for a service the relay doesn't carry yet.
pub fn relay_url(provider: Provider, model: &str) -> Option<String> {
    match provider {
        Provider::Gemini => Some(format!("{ACCOUNTS_URL}/api/ai/gemini/{model}:generateContent")),
        Provider::Anthropic => Some(format!("{ACCOUNTS_URL}/api/ai/anthropic/v1/messages")),
        Provider::OpenAI => Some(format!("{ACCOUNTS_URL}/api/ai/openai/v1/responses")),
        Provider::Projord => Some(format!("{ACCOUNTS_URL}/api/ai/projord/v1/chat/completions")),
        Provider::OpenRouter | Provider::Local => None,
    }
}

/// The relay's address and headers for a request to `provider`: the person's Projord sign-in
/// in place of their own key.
pub fn relay(provider: Provider, model: &str) -> Result<(String, Vec<(String, String)>)> {
    let url = relay_url(provider, model).ok_or_else(|| anyhow!("Projord's AI doesn't carry {} yet", provider.label()))?;
    crate::gate::check(&url)?;
    let token = crate::account::access_token()?.ok_or_else(|| anyhow!("{NOT_SIGNED_IN} Sign in again, or add your own AI key."))?;
    let mut headers = vec![("authorization".into(), format!("Bearer {token}")), ("content-type".into(), "application/json".into())];
    if let Some(id) = task_id() {
        headers.push(("x-projord-task".into(), id));
    }
    Ok((url, headers))
}

thread_local! {
    /// The task running on this thread, if any ([`task_scope`]).
    static TASK: std::cell::RefCell<Option<String>> = const { std::cell::RefCell::new(None) };
}

/// Marks this thread's relay calls as one task until the guard drops: each carries the same
/// `x-projord-task` id, so the relay lets a task that started with usage left finish its steps
/// after usage runs out. New requests still get the out-of-usage line.
pub fn task_scope() -> TaskScope {
    TASK.with(|t| *t.borrow_mut() = Some(uuid::Uuid::new_v4().to_string()));
    TaskScope(())
}

pub struct TaskScope(());

impl Drop for TaskScope {
    fn drop(&mut self) {
        TASK.with(|t| *t.borrow_mut() = None);
        set_step_deadline(None);
    }
}

fn task_id() -> Option<String> {
    TASK.with(|t| t.borrow().clone())
}

/// This thread's relay context (the task id, the step deadline and the [`Hint`]), for a helper
/// thread that makes the task's request (agent.rs, so Stop needn't wait for it).
pub fn thread_context() -> (Option<String>, Option<Duration>, Hint) {
    (task_id(), step_deadline(), hint())
}

/// Takes on another thread's relay context ([`thread_context`]).
pub fn adopt(c: (Option<String>, Option<Duration>, Hint)) {
    TASK.with(|t| *t.borrow_mut() = c.0);
    STEP_DEADLINE.with(|d| d.set(c.1));
    HINT.with(|h| h.set(c.2));
}

/// Whether a request goes to Projord's relay (its answers carry usage, and 429 can mean out of
/// usage).
pub fn is_relay(url: &str) -> bool {
    url.starts_with(&format!("{ACCOUNTS_URL}/api/ai/"))
}

// --- What's left ---------------------------------------------------------------------------------

/// Usage left, 0 to 1, as f32 bits, of whichever limit (day or month) runs out first; UNKNOWN
/// until Projord says.
static LEFT: AtomicU32 = AtomicU32::new(UNKNOWN);
const UNKNOWN: u32 = u32::MAX;
/// When that limit resets.
static RESETS: Mutex<Option<DateTime<Utc>>> = Mutex::new(None);
/// That limit is the month's (`limited_by: "month"`), not the day's.
static MONTH: AtomicBool = AtomicBool::new(false);
/// Set when the relay said usage is out (HTTP 429, `out_of_usage`): until this time, new
/// requests get the line instead of being sent. Cleared by any answer that went through.
static OUT_UNTIL: Mutex<Option<DateTime<Utc>>> = Mutex::new(None);
/// Set while Projord says Free usage is paused for the month (its monthly budget is spent):
/// the line to say instead of "That's all of today's usage". Cleared when Projord says it's back.
static PAUSED: Mutex<Option<String>> = Mutex::new(None);
/// The running engine uses Projord's AI: only then does the bar show the ring.
static ACTIVE: AtomicBool = AtomicBool::new(false);
/// The last share of usage said in the bar from a quarter down (in 5% steps), so each step is
/// said once.
static LOW_SAID: AtomicU32 = AtomicU32::new(UNKNOWN);
/// Where the "15% of today's usage left" notice goes: the running engine's bar.
static UI: Mutex<Option<crate::ui_state::UiHandle>> = Mutex::new(None);

/// Called when an engine starts: whether it uses Projord's AI, and its bar.
pub fn set_active(on: bool, ui: Option<crate::ui_state::UiHandle>) {
    ACTIVE.store(on, Ordering::Relaxed);
    if let Ok(mut u) = UI.lock() {
        *u = if on { ui } else { None };
    }
    crate::overlay::wake();
}

/// What the bar's ring shows: the usage left, while Projord's AI is in use and Projord has
/// said. None otherwise (no ring).
pub fn ring_fraction() -> Option<f32> {
    if !ACTIVE.load(Ordering::Relaxed) {
        return None;
    }
    match LEFT.load(Ordering::Relaxed) {
        UNKNOWN => None,
        bits => Some(f32::from_bits(bits)),
    }
}

#[cfg(test)]
fn ring_fraction_bits() -> Option<f32> {
    match LEFT.load(Ordering::Relaxed) {
        UNKNOWN => None,
        bits => Some(f32::from_bits(bits)),
    }
}

/// Keeps what Projord said is left, and whether the month's limit is the one running out (None:
/// not said, the last one kept).
fn set_left(left: f32, resets: Option<DateTime<Utc>>, month: Option<bool>) {
    let left = if left.is_finite() { left.clamp(0.0, 1.0) } else { return };
    LEFT.store(left.to_bits(), Ordering::Relaxed);
    if let (Some(r), Ok(mut slot)) = (resets, RESETS.lock()) {
        *slot = Some(r);
    }
    if let Some(m) = month {
        MONTH.store(m, Ordering::Relaxed);
    }
    crate::overlay::wake();
    if let Some(text) = low_notice(left) {
        if let Some(ui) = UI.lock().ok().and_then(|u| u.clone()) {
            ui.message(text);
        }
    }
}

/// "15% of today's usage left" (or of this month's), from a quarter down, once for each 5% step
/// (approved mock-up: colour is never the only sign). None above a quarter, or when this step
/// was already said.
fn low_notice(left: f32) -> Option<String> {
    let before = LOW_SAID.load(Ordering::Relaxed);
    let (now, said) = low_step(left, before, month_back());
    LOW_SAID.store(now, Ordering::Relaxed);
    said
}

/// [`low_notice`] without the stored step: the step to keep, and what to say. `month`: the
/// month's limit is the one running out, with when it's back.
fn low_step(left: f32, before: u32, month: Option<Option<DateTime<Utc>>>) -> (u32, Option<String>) {
    if left > 0.25 {
        return (UNKNOWN, None);
    }
    if left <= 0.0 {
        return (before, None);
    }
    let step = ((left * 20.0).ceil() as u32).max(1);
    if before == UNKNOWN || step < before {
        let line = match month {
            Some(back) => month_left_line(left, back),
            None => format!("{} of today's usage left.", percent(left)),
        };
        (step, Some(line))
    } else {
        (before, None)
    }
}

/// Reads the usage the relay's answer carries (`x-projord-usage-left`, `x-projord-usage-resets`).
/// The headers don't say which limit it is, but the day's always resets within 24 hours (midnight
/// UTC), so a reset further off is the month's.
pub fn read_headers(left: Option<&str>, resets: Option<&str>) {
    let Some(left) = left.and_then(|l| l.trim().parse::<f32>().ok()) else { return };
    let resets = resets.and_then(parse_time);
    let month = resets.map(|r| r - Utc::now() > chrono::Duration::hours(25));
    set_left(left, resets, month);
    if let Ok(mut o) = OUT_UNTIL.lock() {
        *o = None;
    }
    set_paused(None);
}

fn set_paused(line: Option<String>) {
    if let Ok(mut p) = PAUSED.lock() {
        *p = line;
    }
}

/// Whether Projord last said Free usage is paused for the month.
pub fn is_paused() -> bool {
    PAUSED.lock().map(|p| p.is_some()).unwrap_or(false)
}

fn parse_time(s: &str) -> Option<DateTime<Utc>> {
    DateTime::parse_from_rfc3339(s.trim()).ok().map(|t| t.with_timezone(&Utc))
}

/// Whether Projord's `limited_by` names the month's limit. Missing (older servers): the day's.
fn is_month(limited_by: &Value) -> bool {
    limited_by.as_str() == Some("month")
}

/// While the month's limit is the one running out: Some, with when it's back.
fn month_back() -> Option<Option<DateTime<Utc>>> {
    MONTH.load(Ordering::Relaxed).then(|| RESETS.lock().ok().and_then(|r| *r))
}

/// The relay refused a request because the day's or the month's usage and any credit packs are
/// used up, or because Free usage is paused for the month.
#[derive(Debug)]
pub struct OutOfUsage {
    pub resets_at: Option<DateTime<Utc>>,
}

impl std::fmt::Display for OutOfUsage {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&out_line(self.resets_at))
    }
}

/// What to say while Free usage is paused: Projord's own message when it sent a usable one, else
/// "Free usage is paused until January 1. Plans and credit packs still work." The date is the
/// UTC day of `resets_at` (the 1st, as Projord counts the month), the way Projord words it.
pub fn pause_line(message: Option<&str>, resets_at: Option<DateTime<Utc>>) -> String {
    if let Some(m) = message.map(str::trim) {
        if !m.is_empty() && m.len() <= 200 && !m.contains(['\n', '<']) {
            return m.to_string();
        }
    }
    format!("Free usage is paused until {}. Plans and credit packs still work.", pause_until(resets_at))
}

/// "January 1": the UTC day Free usage is back, or "the 1st" when Projord didn't say.
pub fn pause_until(resets_at: Option<DateTime<Utc>>) -> String {
    match resets_at {
        Some(at) => at.format("%B %-d").to_string(),
        None => "the 1st".to_string(),
    }
}

impl std::error::Error for OutOfUsage {}

/// A 429 from the relay: Some when it says usage is out (and keeps that), None for any other
/// 429 (a rate limit, retried as usual).
pub fn out_of_usage(body: &str) -> Option<OutOfUsage> {
    let v: Value = serde_json::from_str(body).ok()?;
    let err = &v["error"];
    if err["code"] != "out_of_usage" {
        return None;
    }
    let resets_at = err["resets_at"].as_str().and_then(parse_time).or_else(|| RESETS.lock().ok().and_then(|r| *r));
    if err["free_paused"] == true {
        set_paused(Some(pause_line(err["message"].as_str(), err["resets_at"].as_str().and_then(parse_time))));
    } else {
        set_paused(None);
    }
    set_left(0.0, resets_at, Some(is_month(&err["limited_by"])));
    if let Ok(mut o) = OUT_UNTIL.lock() {
        // Unknown reset: held for a minute, then the relay is asked again.
        *o = Some(resets_at.unwrap_or_else(|| Utc::now() + chrono::Duration::minutes(1)));
    }
    Some(OutOfUsage { resets_at })
}

/// Whether an error (anywhere in its chain) is the relay saying usage is out.
pub fn is_out(e: &anyhow::Error) -> bool {
    e.chain().any(|c| c.downcast_ref::<OutOfUsage>().is_some())
}

/// Before a new request on Projord's AI: the line to say instead, if the relay already said
/// usage is out and it hasn't reset yet. Something already running isn't stopped by this.
pub fn out_now() -> Option<String> {
    let mut o = OUT_UNTIL.lock().ok()?;
    let until = (*o)?;
    if Utc::now() >= until {
        *o = None;
        return None;
    }
    let resets = RESETS.lock().ok().and_then(|r| *r).or(Some(until));
    Some(out_line(resets))
}

/// Said once usage is out: the pause line while Free usage is paused, else [`today_line`].
pub fn out_line(resets_at: Option<DateTime<Utc>>) -> String {
    if let Some(line) = PAUSED.lock().ok().and_then(|p| p.clone()) {
        return line;
    }
    today_line(resets_at, MONTH.load(Ordering::Relaxed))
}

/// "That's all of today's usage until 4 pm. …", or with the month's limit used up, "That's all of
/// your usage until January 5. …"
pub fn today_line(resets_at: Option<DateTime<Utc>>, month: bool) -> String {
    let local = resets_at.map(|at| at.with_timezone(&chrono::Local));
    if month {
        let until = local.map(|at| format!(" until {}", spoken_date(at))).unwrap_or_default();
        return format!(
            "That's all of your usage{until}. I can show you the plans, or you can add your own AI key or use a model on this computer."
        );
    }
    let until = local.map(|at| format!(" until {}", spoken_time(at, chrono::Local::now()))).unwrap_or_default();
    format!(
        "That's all of today's usage{until}. I can show you the plans, or you can add your own AI key or use a model on this computer."
    )
}

/// "15% of this month's usage left. It's back on January 5."
fn month_left_line(left: f32, back: Option<DateTime<Utc>>) -> String {
    let mut s = format!("{} of this month's usage left.", percent(left));
    if let Some(at) = back {
        s.push_str(&format!(" It's back on {}.", spoken_date(at.with_timezone(&chrono::Local))));
    }
    s
}

/// A day said the way people say it: "January 5".
pub fn spoken_date<Tz: TimeZone>(at: DateTime<Tz>) -> String
where
    Tz::Offset: std::fmt::Display,
{
    at.format("%B %-d").to_string()
}

/// A time later today said the way people say it ("4 pm", "4:30 pm", "noon"), or "tomorrow at
/// 1 am" when it's another day.
pub fn spoken_time<Tz: TimeZone>(at: DateTime<Tz>, now: DateTime<Tz>) -> String {
    let (h, m) = (at.hour(), at.minute());
    let clock = match (h, m) {
        (0, 0) => "midnight".to_string(),
        (12, 0) => "noon".to_string(),
        _ => {
            let h12 = if h % 12 == 0 { 12 } else { h % 12 };
            let half = if h < 12 { "am" } else { "pm" };
            if m == 0 { format!("{h12} {half}") } else { format!("{h12}:{m:02} {half}") }
        }
    };
    let days = at.date_naive().num_days_from_ce() - now.date_naive().num_days_from_ce();
    match days {
        d if d <= 0 => clock,
        // Midnight tonight is said as "midnight", not "tomorrow at midnight".
        1 if (h, m) == (0, 0) => clock,
        1 => format!("tomorrow at {clock}"),
        _ => format!("{} at {clock}", at.weekday()),
    }
}

/// "20%", or "less than 1%" when a little is left.
pub fn percent(left: f32) -> String {
    let p = (left * 100.0).round() as u32;
    if p == 0 && left > 0.0 {
        "Less than 1%".to_string()
    } else {
        format!("{p}%")
    }
}

// --- The accounts service ------------------------------------------------------------------------

fn agent() -> &'static ureq::Agent {
    static AGENT: std::sync::OnceLock<ureq::Agent> = std::sync::OnceLock::new();
    AGENT.get_or_init(|| {
        ureq::Agent::config_builder()
            .http_status_as_error(false)
            .timeout_global(Some(Duration::from_secs(8)))
            .build()
            .into()
    })
}

/// A GET from accounts.projord.com, with the sign-in when `signed_in`.
fn get(path: &str, signed_in: bool) -> Result<Value> {
    let url = format!("{ACCOUNTS_URL}{path}");
    crate::gate::check(&url)?;
    let mut req = agent().get(&url);
    if signed_in {
        let token = crate::account::access_token()?.ok_or_else(|| anyhow!("not signed in to a Projord account"))?;
        req = req.header("authorization", format!("Bearer {token}"));
    }
    let mut res = req.call().map_err(|e| anyhow!("couldn't reach Projord ({e})"))?;
    let status = res.status().as_u16();
    if status == 401 && signed_in {
        crate::account::drop_access_token();
    }
    if !(200..300).contains(&status) {
        let text = res.body_mut().read_to_string().unwrap_or_default();
        if status == 403 && crate::account::note_agreement_body(&text) {
            return Err(crate::account::NeedsAgreement.into());
        }
        return Err(anyhow!("Projord answered HTTP {status}"));
    }
    Ok(res.body_mut().read_json()?)
}

/// What `GET /api/usage` says.
#[derive(Debug, Clone, PartialEq)]
pub struct Usage {
    pub left: f32,
    pub resets_at: Option<DateTime<Utc>>,
    /// Credits left from packs, used once the day's usage runs out.
    pub pack_credits: u64,
    /// Free usage is paused for the month (Projord's monthly budget is spent) until `resets_at`.
    pub free_paused: bool,
    /// `left` and `resets_at` are the month's limit (`limited_by: "month"`), not the day's.
    pub month: bool,
}

fn parse_usage(v: &Value) -> Option<Usage> {
    Some(Usage {
        left: v["left_fraction"].as_f64()? as f32,
        resets_at: v["resets_at"].as_str().and_then(parse_time),
        pack_credits: v["packs_credits"].as_u64().unwrap_or(0),
        free_paused: v["free_paused"] == true,
        month: is_month(&v["limited_by"]),
    })
}

/// Asks Projord what's left (and keeps it for the ring).
pub fn fetch_usage() -> Result<Usage> {
    let v = get("/api/usage", true)?;
    crate::voiceprint::note_place(&v);
    let u = parse_usage(&v).ok_or_else(|| anyhow!("Projord sent a usage answer Panoram doesn't understand"))?;
    set_left(u.left, u.resets_at, Some(u.month));
    set_paused(u.free_paused.then(|| pause_line(None, u.resets_at)));
    if u.left > 0.0 || u.pack_credits > 0 {
        if let Ok(mut o) = OUT_UNTIL.lock() {
            *o = None;
        }
    }
    Ok(u)
}

/// "20% of today's usage left. It resets at 4 pm.", or "20% of this month's usage left. It's
/// back on January 5."
pub fn usage_line(u: &Usage) -> String {
    if u.free_paused {
        let mut s = format!("Free usage is paused until {}.", pause_until(u.resets_at));
        if u.pack_credits > 0 {
            s.push_str(&format!(" You have {} from packs, and they still work.", credits(u.pack_credits)));
        }
        return s;
    }
    if u.month {
        let mut s = month_left_line(u.left, u.resets_at);
        if u.pack_credits > 0 {
            s.push_str(&format!(" You also have {} from packs.", credits(u.pack_credits)));
        }
        return s;
    }
    let mut s = format!("{} of today's usage left.", percent(u.left));
    if let Some(at) = u.resets_at {
        s.push_str(&format!(" It resets at {}.", spoken_time(at.with_timezone(&chrono::Local), chrono::Local::now())).replace("at tomorrow at", "tomorrow at"));
    }
    if u.pack_credits > 0 {
        s.push_str(&format!(" You also have {} from packs.", credits(u.pack_credits)));
    }
    s
}

/// The answer to "how much usage do I have left?".
pub fn usage_answer(on_projord: bool) -> String {
    if !on_projord {
        return "You're using your own AI, so nothing counts toward Projord usage. I can tell you what this session has cost, if you'd like.".to_string();
    }
    match fetch_usage() {
        Ok(u) => usage_line(&u),
        Err(e) => {
            crate::logs::append("projord", &format!("usage: {e:#}"));
            "I can't check your usage right now. Try again in a moment.".to_string()
        }
    }
}

// --- Plans ---------------------------------------------------------------------------------------

/// One plan, from Projord's plan list.
#[derive(Debug, Clone, PartialEq)]
pub struct Plan {
    pub id: String,
    pub name: String,
    /// Prices in cents; None for a plan priced by contract (Enterprise).
    pub month: Option<u64>,
    pub year: Option<u64>,
    /// Usage as a multiple of Free's.
    pub multiple: Option<f64>,
    /// Enterprise: the lowest price of a seat in cents, a month and a year (`seat_price_cents`),
    /// once Projord's list gives it.
    pub seat: Option<(u64, Option<u64>)>,
    /// Enterprise: Projord's page that works out the price for a team and sells it (`url`, on
    /// accounts.projord.com), once Projord's list gives it.
    pub page: Option<String>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Pack {
    /// Projord's id for it, to buy it (empty when the list didn't give one).
    pub id: String,
    pub cents: u64,
    /// Credits it adds.
    pub credits: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct Plans {
    pub plans: Vec<Plan>,
    pub packs: Vec<Pack>,
    /// False while plans can't be bought yet ("Coming soon" on the plans page).
    pub on_sale: Option<bool>,
}

/// Projord's public plan list, `GET /api/plans`: the same list the plans page shows.
pub fn parse_plans(v: &Value) -> Option<Plans> {
    let plans: Vec<Plan> = v["plans"]
        .as_array()?
        .iter()
        .filter_map(|p| {
            let name = p["name"].as_str()?.to_string();
            Some(Plan {
                id: p["id"].as_str().unwrap_or(&name).to_lowercase(),
                month: p["price_cents"]["month"].as_u64(),
                year: p["price_cents"]["year"].as_u64(),
                multiple: p["free_multiple"].as_f64(),
                seat: p["seat_price_cents"]["month"].as_u64().map(|m| (m, p["seat_price_cents"]["year"].as_u64())),
                page: p["url"].as_str().filter(|u| u.starts_with(ACCOUNTS_PAGES)).map(str::to_string), // gate: compares an address
                name,
            })
        })
        .collect();
    if plans.is_empty() {
        return None;
    }
    let packs = v["packs"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|p| Some(Pack { id: p["id"].as_str().unwrap_or("").to_string(), cents: p["price_cents"].as_u64()?, credits: p["credits"].as_u64() }))
        .collect();
    Some(Plans { plans, packs, on_sale: v["sales_open"].as_bool() })
}

pub fn fetch_plans() -> Result<Plans> {
    let v = get("/api/plans", false)?;
    parse_plans(&v).ok_or_else(|| anyhow!("Projord sent a plan list Panoram doesn't understand"))
}

/// "$10", or "$9.50".
pub fn dollars(cents: u64) -> String {
    if cents % 100 == 0 {
        format!("${}", cents / 100)
    } else {
        format!("${}.{:02}", cents / 100, cents % 100)
    }
}

/// "5,000 credits", or "1 credit".
pub fn credits(n: u64) -> String {
    let digits = n.to_string();
    let mut out = String::new();
    for (i, c) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i) % 3 == 0 {
            out.push(',');
        }
        out.push(c);
    }
    format!("{out} credit{}", if n == 1 { "" } else { "s" })
}

/// "4", or "2.5".
pub fn number(x: f64) -> String {
    if (x - x.round()).abs() < 0.01 {
        format!("{}", x.round() as i64)
    } else {
        format!("{x:.1}")
    }
}

/// "a, b and c".
fn and_list(items: &[String]) -> String {
    match items {
        [] => String::new(),
        [one] => one.clone(),
        [rest @ .., last] => format!("{}, and {last}", rest.join(", ")),
    }
}

const SHOW: &str = "I can open the plans page if you'd like to see them.";
const CANT_CHECK: &str = "I can't check the plans right now, but I can open the plans page for you.";

/// The answer to "what plans are there?": each paid plan with its price a month and a year, so
/// neither is forgotten when choosing.
pub fn plans_line(p: &Plans) -> String {
    let free = p.plans.iter().find(|x| x.month == Some(0));
    let paid: Vec<&Plan> = p.plans.iter().filter(|x| x.month.is_some_and(|m| m > 0)).collect();
    let teams: Vec<&Plan> = p.plans.iter().filter(|x| x.month.is_none()).collect();
    let mut s = free.map(|f| format!("There's {}. ", f.name)).unwrap_or_default();
    for (i, x) in paid.iter().enumerate() {
        let usage = match x.multiple {
            Some(m) if i == 0 => format!(", with {} times Free's usage", number(m)),
            Some(m) => format!(", with {} times", number(m)),
            None => String::new(),
        };
        s.push_str(&format!("{} is {}{usage}. ", x.name, price(x.month.unwrap_or(0), x.year)));
    }
    for x in teams {
        s.push_str(&team_line(x));
        s.push(' ');
    }
    if p.on_sale == Some(false) {
        s.push_str("They go on sale soon. ");
    }
    s.push_str(SHOW);
    s
}

/// "$20 a month, or $200 a year", or "$20 a month" without a yearly price.
pub fn price(month: u64, year: Option<u64>) -> String {
    match year {
        Some(y) if y > 0 => format!("{} a month, or {} a year", dollars(month), dollars(y)),
        _ => format!("{} a month", dollars(month)),
    }
}

/// Enterprise's price, said: from its seat price once Projord's list has one.
fn team_line(x: &Plan) -> String {
    match x.seat {
        Some((m, y)) => format!("{} seats start at {}.", x.name, price(m, y)),
        None => format!("{} is priced for your team.", x.name),
    }
}

/// The answer to "how much is Pro?". `name` as said.
pub fn plan_price_line(p: &Plans, name: &str) -> String {
    let Some(x) = p.plans.iter().find(|x| x.name.eq_ignore_ascii_case(name) || x.id.eq_ignore_ascii_case(name)) else {
        let names: Vec<String> = p.plans.iter().map(|x| x.name.clone()).collect();
        return format!("There's no plan called {name}. The plans are {}. {SHOW}", and_list(&names).replace(", and", " and"));
    };
    let usage = x.multiple.filter(|_| x.month != Some(0)).map(|m| format!(", with {} times Free's usage", number(m))).unwrap_or_default();
    let mut s = match (x.month, x.year) {
        (Some(0), _) => format!("{} costs nothing.", x.name),
        (Some(m), Some(y)) if y > 0 => format!("{} is {} a month, or {} a year{usage}.", x.name, dollars(m), dollars(y)),
        (Some(m), _) => format!("{} is {} a month{usage}.", x.name, dollars(m)),
        (None, _) => team_line(x),
    };
    if p.on_sale == Some(false) && x.month.is_some_and(|m| m > 0) {
        s.push_str(" It goes on sale soon.");
    }
    s.push(' ');
    s.push_str(SHOW);
    s
}

/// The answer to "how much are credit packs?".
pub fn packs_line(p: &Plans) -> String {
    if p.packs.is_empty() {
        return format!("There are no credit packs right now. {SHOW}");
    }
    let mut s = if p.packs.iter().all(|k| k.credits.is_some()) {
        let each: Vec<String> = p
            .packs
            .iter()
            .enumerate()
            .map(|(i, k)| {
                let c = credits(k.credits.unwrap_or(0));
                if i == 0 { format!("The {} pack gives {c}", dollars(k.cents)) } else { format!("the {} pack {c}", dollars(k.cents)) }
            })
            .collect();
        format!("{}. ", and_list(&each).replace(", and", " and"))
    } else {
        let prices: Vec<String> = p.packs.iter().map(|k| dollars(k.cents)).collect();
        format!("Credit packs are {}. ", and_list(&prices).replace(", and", " and"))
    };
    s.push_str("Credits are used once the day's usage runs out. ");
    s.push_str(SHOW);
    s
}

/// The answer to a plans question, fetched live.
pub fn answer(asked: &Ask) -> String {
    match asked {
        Ask::UsageLeft => usage_answer(true),
        Ask::ShowPlans => {
            crate::connect::open_page(PLANS_PAGE); // gate: a page opened in the browser
            "I've opened the plans page.".to_string()
        }
        Ask::Plans | Ask::Price(_) | Ask::Packs => match fetch_plans() {
            Ok(p) => match asked {
                Ask::Price(name) => plan_price_line(&p, name),
                Ask::Packs => packs_line(&p),
                _ => plans_line(&p),
            },
            Err(e) => {
                crate::logs::append("projord", &format!("plans: {e:#}"));
                CANT_CHECK.to_string()
            }
        },
    }
}

// --- By voice ------------------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Ask {
    UsageLeft,
    Plans,
    /// A plan's price, by the name said.
    Price(String),
    Packs,
    ShowPlans,
}

fn phrase(text: &str) -> String {
    let lower = text.to_lowercase().replace('\u{2019}', "'");
    const FILLER: &[&str] = &[
        "hey", "pano", "panno", "panoram", "please", "can", "could", "would", "you", "now", "ok", "okay", "just", "so",
        "um", "uh", "tell", "me",
    ];
    lower
        .split(|c: char| !(c.is_alphanumeric() || c == '\'' || c == '%'))
        .filter(|w| !w.is_empty() && !FILLER.contains(w))
        .collect::<Vec<_>>()
        .join(" ")
}

/// Plan names heard without the word "plan" ("how much is Pro?"). Only for hearing the question:
/// the answer always comes from Projord's live list.
const PLAN_WORDS: &[&str] = &["free", "plus", "pro", "max", "enterprise"];

/// What was asked, if it's about usage or plans.
pub fn ask(text: &str) -> Option<Ask> {
    let p = phrase(text);
    let p = p.as_str();
    if matches!(
        p,
        "how much usage do i have left" | "how much usage have i got left" | "how much usage is left" | "how much usage left"
            | "how much usage do i have" | "how much usage have i got" | "usage left" | "my usage" | "what's my usage"
            | "what is my usage" | "check my usage" | "how much do i have left" | "how much have i got left"
            | "how much is left" | "how much usage i have left" | "what's left of my usage" | "is my usage running out"
            | "when does my usage reset" | "when does usage reset"
    ) {
        return Some(Ask::UsageLeft);
    }
    if matches!(
        p,
        "show the plans" | "show plans" | "show my plan" | "show plan" | "open the plans" | "open plans" | "open the plans page"
            | "open plans page" | "show the plans page" | "see the plans" | "i want to see the plans"
    ) {
        return Some(Ask::ShowPlans);
    }
    if matches!(
        p,
        "what plans are there" | "what are the plans" | "what plans do you have" | "which plans are there" | "plans"
            | "the plans" | "what plans" | "what plans can i get" | "what plans does projord have" | "projord plans"
            | "what do the plans cost" | "how much are the plans" | "how much do the plans cost" | "plans and prices"
            | "what are your plans" | "about the plans"
    ) {
        return Some(Ask::Plans);
    }
    if matches!(
        p,
        "credit packs" | "how much are credit packs" | "how much are the credit packs" | "what credit packs are there"
            | "what are credit packs" | "how much do credit packs cost" | "credits" | "how much are credits"
    ) {
        return Some(Ask::Packs);
    }
    // "How much is (the) Pro (plan)?", "what does Max cost?", "price of the Plus plan".
    let w: Vec<&str> = p.split(' ').filter(|w| !matches!(*w, "the" | "a")).collect();
    let name = match w.as_slice() {
        ["how", "much", "is" | "does" | "for", n, "plan", ..] | ["what", "does", n, "plan", "cost"] | ["price" | "cost", "of", n, "plan"] => {
            Some(*n)
        }
        ["how", "much", "is" | "for", n] | ["what", "does", n, "cost"] | ["how", "much", "does", n, "cost"] | ["price" | "cost", "of", n]
            if PLAN_WORDS.contains(n) =>
        {
            Some(*n)
        }
        _ => None,
    };
    name.map(|n| Ask::Price(n.to_string()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::FixedOffset;
    use serde_json::json;

    #[test]
    fn hears_usage_and_plans() {
        assert_eq!(ask("How much usage do I have left?"), Some(Ask::UsageLeft));
        assert_eq!(ask("Pano, what's my usage?"), Some(Ask::UsageLeft));
        assert_eq!(ask("What plans are there?"), Some(Ask::Plans));
        assert_eq!(ask("How much is Pro?"), Some(Ask::Price("pro".into())));
        assert_eq!(ask("How much is the Max plan?"), Some(Ask::Price("max".into())));
        assert_eq!(ask("What does Plus cost?"), Some(Ask::Price("plus".into())));
        assert_eq!(ask("Show me the plans."), Some(Ask::ShowPlans));
        assert_eq!(ask("How much are credit packs?"), Some(Ask::Packs));
        assert_eq!(ask("How much is bitcoin?"), None);
        assert_eq!(ask("Open Chrome"), None);
        assert_eq!(ask("Show me the weather"), None);
    }

    fn list() -> Plans {
        parse_plans(&json!({
            "plans": [
                { "id": "free", "name": "Free", "price_cents": { "month": 0, "year": 0 }, "free_multiple": 1 },
                { "id": "plus", "name": "Plus", "price_cents": { "month": 1000, "year": 10000 }, "free_multiple": 4 },
                { "id": "pro", "name": "Pro", "price_cents": { "month": 2000, "year": 20000 }, "free_multiple": 7 },
                { "id": "max", "name": "Max", "price_cents": { "month": 6000, "year": 60000 }, "free_multiple": 20 },
                { "id": "enterprise", "name": "Enterprise" }
            ],
            "packs": [
                { "id": "credits-5", "price_cents": 500, "credits": 5000 },
                { "id": "credits-10", "price_cents": 1000, "credits": 10000 },
                { "id": "credits-25", "price_cents": 2500, "credits": 25000 }
            ]
        }))
        .unwrap()
    }

    #[test]
    fn answers_from_the_list() {
        let p = list();
        assert_eq!(
            plans_line(&p),
            "There's Free. Plus is $10 a month, or $100 a year, with 4 times Free's usage. Pro is $20 a month, or $200 a year, with 7 times. \
Max is $60 a month, or $600 a year, with 20 times. Enterprise is priced for your team. I can open the plans page if you'd like to see them."
        );
        assert_eq!(
            plan_price_line(&p, "pro"),
            "Pro is $20 a month, or $200 a year, with 7 times Free's usage. I can open the plans page if you'd like to see them."
        );
        assert!(plan_price_line(&p, "enterprise").starts_with("Enterprise is priced for your team."));
        // Once Projord's list gives Enterprise's seat price and page, Pano says the price.
        let mut v = json!({ "plans": [{ "id": "enterprise", "name": "Enterprise", "seat_price_cents": { "month": 1250, "year": 12500 }, "url": "https://accounts.projord.com/enterprise" }] });
        let e = parse_plans(&v).unwrap();
        assert_eq!(e.plans[0].page.as_deref(), Some("https://accounts.projord.com/enterprise"));
        assert!(plans_line(&e).starts_with("Enterprise seats start at $12.50 a month, or $125 a year."));
        v["plans"][0]["url"] = json!("https://elsewhere.example/enterprise");
        assert_eq!(parse_plans(&v).unwrap().plans[0].page, None, "only Projord's own pages");
        // Buying is for Pano's main model (the checkout in the bubble), not the plans page.
        assert_eq!(ask("Buy a plan"), None);
        assert!(plan_price_line(&p, "ultra").starts_with("There's no plan called ultra. The plans are Free, Plus, Pro, Max and Enterprise."));
        assert_eq!(
            packs_line(&p),
            "The $5 pack gives 5,000 credits, the $10 pack 10,000 credits and the $25 pack 25,000 credits. Credits are used once the day's usage runs out. I can open the plans page if you'd like to see them."
        );
        let mut soon = p.clone();
        soon.on_sale = Some(false);
        assert!(plan_price_line(&soon, "Max").contains("It goes on sale soon."));
        assert!(parse_plans(&json!({ "plans": [] })).is_none());
    }

    #[test]
    fn says_times() {
        let tz = FixedOffset::west_opt(5 * 3600).unwrap();
        let now = tz.with_ymd_and_hms(2026, 12, 20, 10, 0, 0).unwrap();
        assert_eq!(spoken_time(tz.with_ymd_and_hms(2026, 12, 20, 16, 0, 0).unwrap(), now), "4 pm");
        assert_eq!(spoken_time(tz.with_ymd_and_hms(2026, 12, 20, 16, 30, 0).unwrap(), now), "4:30 pm");
        assert_eq!(spoken_time(tz.with_ymd_and_hms(2026, 12, 20, 12, 0, 0).unwrap(), now), "noon");
        assert_eq!(spoken_time(tz.with_ymd_and_hms(2026, 12, 21, 0, 0, 0).unwrap(), now), "midnight");
        assert_eq!(spoken_time(tz.with_ymd_and_hms(2026, 12, 21, 1, 0, 0).unwrap(), now), "tomorrow at 1 am");
    }

    #[test]
    fn reads_usage_and_running_out() {
        let u = parse_usage(&json!({ "left_fraction": 0.2, "resets_at": "2026-12-21T00:00:00Z", "packs_credits": 0 })).unwrap();
        assert!((u.left - 0.2).abs() < 1e-6);
        let line = usage_line(&u);
        assert!(line.starts_with("20% of today's usage left. It resets at "), "{line}");
        let packs = Usage { left: 0.004, resets_at: None, pack_credits: 5000, free_paused: false, month: false };
        assert_eq!(usage_line(&packs), "Less than 1% of today's usage left. You also have 5,000 credits from packs.");
        assert_eq!(credits(1), "1 credit");
        assert_eq!(credits(1234567), "1,234,567 credits");
        assert!(out_of_usage(r#"{"error":{"code":"rate_limited","message":"slow down"}}"#).is_none());
        let out = out_of_usage(r#"{"error":{"code":"out_of_usage","message":"Out","resets_at":"2099-01-01T00:00:00Z"}}"#).unwrap();
        assert!(out.to_string().starts_with("That's all of today's usage until "));
        assert!(out_now().is_some(), "new requests wait for the reset");
        assert!(is_out(&anyhow::Error::new(out).context("asking")));
        read_headers(Some("0.6"), None);
        assert!(out_now().is_none(), "an answer that went through clears it");
        assert!(out_line(None).ends_with("add your own AI key or use a model on this computer."));

        // Projord's monthly budget is spent: Free usage pauses until the 1st, said as Projord says it.
        let paused = r#"{"error":{"code":"out_of_usage","message":"Free usage is paused until January 1. Plans and credit packs still work.","resets_at":"2099-01-01T00:00:00Z","free_paused":true}}"#;
        let out = out_of_usage(paused).unwrap();
        assert_eq!(out.to_string(), "Free usage is paused until January 1. Plans and credit packs still work.");
        assert!(is_paused());
        assert_eq!(ring_fraction_bits(), Some(0.0), "the ring shows none left");
        assert_eq!(out_now().as_deref(), Some("Free usage is paused until January 1. Plans and credit packs still work."));
        assert_eq!(out_line(None), "Free usage is paused until January 1. Plans and credit packs still work.");
        // Without a message, the same line from resets_at.
        out_of_usage(r#"{"error":{"code":"out_of_usage","resets_at":"2099-02-01T00:00:00Z","free_paused":true}}"#).unwrap();
        assert_eq!(out_line(None), "Free usage is paused until February 1. Plans and credit packs still work.");
        // An answer that went through (a credit pack, or Free back on) ends the pause.
        read_headers(Some("0.0"), None);
        assert!(!is_paused());
        assert!(out_line(None).starts_with("That's all of today's usage"));
        // A day's refusal after a pause is worded as the day's again.
        out_of_usage(paused).unwrap();
        out_of_usage(r#"{"error":{"code":"out_of_usage","message":"You're out of usage for today.","resets_at":"2099-01-01T00:00:00Z"}}"#).unwrap();
        assert!(!is_paused());
        // The month's limit used up: never called today's, and said with the day it's back.
        let month = r#"{"error":{"code":"out_of_usage","message":"You're out of usage until January 5.","resets_at":"2099-01-05T12:00:00Z","limited_by":"month"}}"#;
        let out = out_of_usage(month).unwrap();
        assert_eq!(
            out.to_string(),
            "That's all of your usage until January 5. I can show you the plans, or you can add your own AI key or use a model on this computer."
        );
        assert!(out_now().unwrap().starts_with("That's all of your usage until January 5."));
        // A later day's refusal (no limited_by: an older server) is worded as the day's again.
        out_of_usage(r#"{"error":{"code":"out_of_usage","resets_at":"2099-01-01T12:00:00Z"}}"#).unwrap();
        assert!(out_line(None).starts_with("That's all of today's usage"));
        read_headers(Some("0.6"), None);
    }

    #[test]
    fn words_the_months_usage() {
        let jan5 = Utc.with_ymd_and_hms(2027, 1, 5, 12, 0, 0).unwrap();
        let u = parse_usage(&json!({ "left_fraction": 0.2, "resets_at": "2027-01-05T12:00:00Z", "limited_by": "month", "month_left_fraction": 0.2, "month_resets_at": "2027-01-05T12:00:00Z" })).unwrap();
        assert!(u.month);
        assert_eq!(usage_line(&u), "20% of this month's usage left. It's back on January 5.");
        let packs = Usage { pack_credits: 300, ..u.clone() };
        assert_eq!(usage_line(&packs), "20% of this month's usage left. It's back on January 5. You also have 300 credits from packs.");
        assert!(!parse_usage(&json!({ "left_fraction": 0.2, "limited_by": "day" })).unwrap().month);
        assert!(!parse_usage(&json!({ "left_fraction": 0.2 })).unwrap().month, "older servers: the day's");
        assert_eq!(
            today_line(Some(jan5), true),
            "That's all of your usage until January 5. I can show you the plans, or you can add your own AI key or use a model on this computer."
        );
        assert!(today_line(None, true).starts_with("That's all of your usage. I can show you"));
        assert!(today_line(Some(jan5), false).starts_with("That's all of today's usage until "));
        let (_, said) = low_step(0.15, UNKNOWN, Some(Some(jan5)));
        assert_eq!(said.as_deref(), Some("15% of this month's usage left. It's back on January 5."));
        assert_eq!(low_step(0.15, UNKNOWN, Some(None)).1.as_deref(), Some("15% of this month's usage left."));
        assert_eq!(spoken_date(FixedOffset::west_opt(5 * 3600).unwrap().with_ymd_and_hms(2027, 1, 5, 0, 0, 0).unwrap()), "January 5");
    }

    #[test]
    fn words_a_free_pause() {
        let jan1 = Utc.with_ymd_and_hms(2027, 1, 1, 0, 0, 0).unwrap();
        assert_eq!(pause_line(None, Some(jan1)), "Free usage is paused until January 1. Plans and credit packs still work.");
        assert_eq!(pause_line(Some("  "), None), "Free usage is paused until the 1st. Plans and credit packs still work.");
        assert_eq!(pause_line(Some("Free usage is paused until March 1."), Some(jan1)), "Free usage is paused until March 1.");
        let long = "x".repeat(300);
        assert!(pause_line(Some(&long), Some(jan1)).starts_with("Free usage is paused until January 1."), "an odd message isn't said");
        assert!(pause_line(Some("<html>"), Some(jan1)).starts_with("Free usage is paused until January 1."));
        let u = parse_usage(&json!({ "left_fraction": 0, "resets_at": "2027-01-01T00:00:00Z", "packs_credits": 2000, "free_paused": true })).unwrap();
        assert!(u.free_paused);
        assert_eq!(usage_line(&u), "Free usage is paused until January 1. You have 2,000 credits from packs, and they still work.");
        let u = parse_usage(&json!({ "left_fraction": 0, "resets_at": "2027-01-01T00:00:00Z" })).unwrap();
        assert!(!u.free_paused);
    }

    #[test]
    fn says_low_usage_once_per_step() {
        assert_eq!(low_step(0.6, 3, None), (UNKNOWN, None));
        let (step, said) = low_step(0.24, UNKNOWN, None);
        assert_eq!(said.as_deref(), Some("24% of today's usage left."));
        assert_eq!(low_step(0.23, step, None).1, None, "same 5% step");
        assert_eq!(low_step(0.18, step, None).1.as_deref(), Some("18% of today's usage left."));
        assert_eq!(low_step(0.0, step, None), (step, None));
    }

    #[test]
    fn picks_a_model_by_level() {
        assert_eq!(pick(Level::Simple, true), Pick::Local, "simple ones on this computer when there's a model");
        assert_eq!(pick(Level::Simple, false), Pick::Relay(route(Level::Simple)));
        assert_eq!(pick(Level::Hard, true), Pick::Relay(route(Level::Hard)), "local only for simple ones");
        assert_eq!(Level::Everyday.step_up(), Some(Level::Hard));
        assert_eq!(Level::Hard.step_up(), None);
        // Each level has a model at more than one company, and the step up follows its own list.
        for (level, list) in ROUTES {
            let companies: std::collections::HashSet<_> = list.iter().map(|r| r.provider).collect();
            assert!(companies.len() >= 2, "{level:?} has a second company to fail over to");
            assert_eq!(&chain(level)[..list.len()].iter().map(|s| s.agent_model.as_str()).collect::<Vec<_>>(), &list.iter().map(|r| r.model).collect::<Vec<_>>());
        }
        let everyday = chain(Level::Everyday);
        assert!(everyday.iter().all(|s| s.projord && s.fast_model.as_deref() == Some(s.agent_model.as_str())));
        assert!(chain(Level::Everyday).iter().any(|s| s.agent_model == "claude-haiku-5-5"), "steps up to the hard models");
        assert_eq!(route(Level::Hard).model, LUNA);
        assert!(ROUTES.iter().all(|(_, l)| l.last().unwrap().provider == Provider::Gemini), "Gemini last until its grid is read");
        let models: Vec<&str> = everyday.iter().map(|s| s.agent_model.as_str()).collect();
        assert_eq!(models.len(), models.iter().collect::<std::collections::HashSet<_>>().len(), "each model once");
    }

    #[test]
    fn own_model_goes_where_projord_measured_it() {
        let v = serde_json::json!({ "levels": { "simple": { "before": SONNET }, "everyday": { "before": null } }, "refresh_s": 60 });
        let (places, refresh) = parse_places(&v).unwrap();
        assert_eq!(places, [Some(SONNET.to_string()), None, None], "a level it doesn't name stays last");
        assert_eq!(refresh, 300, "asked again no sooner than every 5 minutes");
        let base = ROUTES[0].1;
        assert_eq!(place_before(places[0].as_deref(), base), 1, "just before the model it beat");
        assert_eq!(place_before(None, base), usize::MAX);
        assert_eq!(place_before(Some("a-model-panoram-no-longer-lists"), base), usize::MAX, "unknown: last");
        for bad in [serde_json::json!({}), serde_json::json!({ "levels": { "hard": { "before": 3 } } })] {
            assert!(parse_places(&bad).is_none(), "{bad}");
        }
        assert_eq!(parse_places(&serde_json::json!({ "levels": {} })).unwrap().1, 3600, "an hour unless the server says");
    }

    #[test]
    fn explores_a_share_of_members_tasks_only() {
        let v = serde_json::json!({ "levels": { "everyday": { "before": null, "explore": 0.1 }, "hard": { "before": null, "explore": 7 },
            "simple": { "before": null, "explore": "lots" } }, "refresh_s": 60 });
        assert_eq!(parse_explore(&v), [0.0, 0.1, MOST_EXPLORE], "capped; anything but a number is none");
        assert!(explores_with(0.1, true, true, 0.05));
        assert!(!explores_with(0.1, true, true, 0.5), "over the share: the usual order");
        assert!(!explores_with(0.1, true, false, 0.0), "not a Training Program member");
        assert!(!explores_with(0.1, false, true, 0.0), "Projord's own model off");
        assert!(!explores_with(0.0, true, true, 0.0));
    }

    #[test]
    fn dump_routes_lists_every_level_without_projords_own() {
        let v = dump_routes();
        for (level, list) in ROUTES {
            let got = v["levels"][level_name(level)].as_array().unwrap();
            assert_eq!(got.len(), list.len());
            for (g, r) in got.iter().zip(list) {
                assert_eq!(g["model"], r.model);
                assert_ne!(g["service"], "projord");
            }
        }
    }

    #[test]
    fn projords_own_model_only_when_switched_on() {
        // Off: the measured lists, unchanged.
        for (level, list) in ROUTES {
            assert_eq!(routes_with(level, false), list.to_vec(), "{level:?}");
            assert!(chain_with(level, false).iter().all(|s| s.provider != Provider::Projord));
        }
        assert!(OWN_MODEL_ON.load(Ordering::Relaxed), "on from launch unless config.json turns it off");
        // On: in its measured place for simple and everyday requests; until it's compared, after
        // the measured models.
        for level in [Level::Simple, Level::Everyday] {
            let list = routes_with(level, true);
            let n = list.len() - 1;
            assert_eq!(list[n], Route { provider: Provider::Projord, model: OWN_MODEL });
            assert_eq!(&list[..n], routes_with(level, false).as_slice(), "the measured models come first");
            let chain = chain_with(level, true);
            let own = chain.iter().position(|s| s.provider == Provider::Projord).unwrap();
            assert_eq!(chain[own].agent_model, OWN_MODEL);
            assert!(chain[own].projord && chain[own].api_key.is_empty(), "through the relay, with the sign-in");
        }
        // Hard tasks get it last too, but a web question never does (no web search of its own).
        let hard = routes_with(Level::Hard, true);
        assert_eq!(hard.last(), Some(&Route { provider: Provider::Projord, model: OWN_MODEL }));
        assert!(question_chain_with(true, true).iter().all(|s| s.provider != Provider::Projord));
        assert!(question_chain_with(false, true).iter().any(|s| s.provider == Provider::Projord));
        // Each model once, however many levels a request steps up through.
        let models: Vec<String> = chain_with(Level::Simple, true).into_iter().map(|s| s.agent_model).collect();
        assert_eq!(models.len(), models.iter().collect::<std::collections::HashSet<_>>().len());
        // Its failures move on like any other company's.
        let chain = chain_with(Level::Everyday, true);
        let own = chain.iter().position(|s| s.provider == Provider::Projord).unwrap();
        let (i, _) = failover(&chain[own..], |s| if s.provider == Provider::Projord { Err(anyhow!("HTTP 503: down")) } else { Ok(()) }).unwrap();
        assert_eq!(i, 1, "its failures move on like any other company's");
    }

    #[test]
    fn fails_over_to_the_next_company() {
        let chain = chain(Level::Everyday);
        let mut tried = vec![];
        let (i, v) = failover(&chain, |s| {
            tried.push(s.provider);
            if tried.len() < 2 { Err(anyhow!("HTTP 503: down")) } else { Ok(s.agent_model.clone()) }
        })
        .unwrap();
        assert_eq!((i, v.as_str()), (1, chain[1].agent_model.as_str()));
        assert_ne!(tried[0], tried[1], "the next one is at another company");
        let out = failover(&chain, |_| -> Result<()> { Err(OutOfUsage { resets_at: None }.into()) });
        assert!(is_out(&out.unwrap_err()), "out of usage isn't moved on");
        let mut n = 0;
        let signed_out = failover(&chain, |_| -> Result<()> {
            n += 1;
            Err(anyhow!("{NOT_SIGNED_IN} Sign in again."))
        });
        assert!(signed_out.is_err() && n == 1, "signed out isn't moved on");
    }

    #[test]
    fn races_a_slow_model() {
        let chain = chain(Level::Everyday);
        let slow = chain[0].agent_model.clone();
        let f = std::sync::Arc::new(move |s: &RunSettings| -> Result<String> {
            if s.agent_model == slow {
                std::thread::sleep(Duration::from_secs(3));
            }
            Ok(s.agent_model.clone())
        });
        let t = std::time::Instant::now();
        let (i, got) = race(&chain, Duration::from_millis(100), f).unwrap();
        assert_eq!((i, got), (1, chain[1].agent_model.clone()));
        assert!(t.elapsed() < Duration::from_secs(2));
        // A model that fails moves on at once, without waiting.
        let failing = chain[0].agent_model.clone();
        let f = std::sync::Arc::new(move |s: &RunSettings| -> Result<String> {
            if s.agent_model == failing {
                anyhow::bail!("HTTP 503: down");
            }
            Ok(s.agent_model.clone())
        });
        assert_eq!(race(&chain, Duration::from_secs(30), f).unwrap().0, 1);
    }

    #[test]
    fn tells_when_their_own_key_is_out() {
        let out = |t: &str| key_trouble(&anyhow!("{t}"));
        assert_eq!(out(r#"HTTP 429: {"error":{"type":"insufficient_quota"}}"#), Some(KeyTrouble::OutOfCredit));
        assert_eq!(out("HTTP 400: Your credit balance is too low to access the Anthropic API."), Some(KeyTrouble::OutOfCredit));
        assert_eq!(out(r#"HTTP 429: {"error":{"status":"RESOURCE_EXHAUSTED"}}"#), Some(KeyTrouble::OutOfCredit));
        assert_eq!(out("HTTP 402: Insufficient credits"), Some(KeyTrouble::OutOfCredit));
        assert_eq!(out("HTTP 429: rate limited"), Some(KeyTrouble::NotAnswering));
        assert_eq!(out("HTTP 529: overloaded"), Some(KeyTrouble::NotAnswering));
        assert_eq!(out("network error: connection refused"), Some(KeyTrouble::NotAnswering));
        assert_eq!(out("HTTP 400: bad request"), None);
        assert_eq!(out("HTTP 401: invalid x-api-key"), None);
        assert_eq!(switch_line(Provider::OpenAI, KeyTrouble::OutOfCredit), "Your OpenAI key is out of credit, so I'm using your Projord usage now.");
        let f = fallback_settings(&settings_for(route(Level::Simple)));
        assert!(f.projord && !can_fall_back(&f), "Projord's AI has nothing behind it");
    }

    #[test]
    fn marks_a_task_relay_calls() {
        assert_eq!(task_id(), None);
        let first = {
            let _task = task_scope();
            let id = task_id().expect("an id while the task runs");
            assert_eq!(task_id().as_deref(), Some(id.as_str()), "the same id for each call");
            id
        };
        assert_eq!(task_id(), None, "none once the task ends");
        let _next = task_scope();
        assert_ne!(task_id(), Some(first), "a new id for each task");
    }

    #[test]
    fn tells_projords_server_about_the_request() {
        // Outside a task: quick, step 0.
        assert_eq!(hint().json(), serde_json::json!({ "effort": "quick", "stuck": 0, "step": 0 }));
        {
            let _task = task_scope();
            set_task_progress(1, 0);
            set_step_deadline(Some(Level::Everyday));
            assert_eq!(hint(), Hint { complex: false, stuck: 0, step: 1 });
            set_task_progress(4, 2);
            // Stepping up to the hard level keeps the count.
            set_step_deadline(Some(Level::Hard));
            assert_eq!(hint().json(), serde_json::json!({ "effort": "complex", "stuck": 2, "step": 4 }));
            // A helper thread making the request carries the same hint.
            let c = thread_context();
            let seen = std::thread::spawn(move || {
                adopt(c);
                hint()
            })
            .join()
            .unwrap();
            assert_eq!(seen, hint());
        }
        assert_eq!(hint(), Hint::default(), "none once the task ends");
    }

    #[test]
    fn reads_which_model_answered() {
        assert_eq!(answered(&serde_json::json!({ "model": "projord-standard" })).as_deref(), Some("projord-standard"));
        assert_eq!(answered(&serde_json::json!({ "model": OWN_MODEL })), None, "only the name asked for");
        assert_eq!(answered(&serde_json::json!({ "model": "gpt-6-luna" })), None);
        assert_eq!(answered(&serde_json::json!({})), None);
    }

    #[test]
    fn knows_the_relay() {
        let url = relay_url(Provider::Gemini, "gemini-3.8-flash").unwrap();
        assert_eq!(url, "https://accounts.projord.com/api/ai/gemini/gemini-3.8-flash:generateContent");
        assert!(is_relay(&url));
        for (_, list) in ROUTES {
            for r in list {
                assert!(relay_url(r.provider, r.model).unwrap().starts_with("https://accounts.projord.com/api/ai/"), "{r:?}");
            }
        }
        assert_eq!(relay_url(Provider::Projord, OWN_MODEL).unwrap(), "https://accounts.projord.com/api/ai/projord/v1/chat/completions");
        for level in [Level::Simple, Level::Everyday, Level::Hard] {
            for r in routes_with(level, true) {
                assert!(is_relay(&relay_url(r.provider, r.model).unwrap()), "{r:?}");
            }
        }
        assert!(relay_url(Provider::Local, "open-model:4b").is_none(), "a model on this computer never goes through Projord");
        assert!(!is_relay("https://accounts.projord.com/api/usage"));
        assert!(!is_relay(&crate::llm::gemini_url("gemini-3.8-flash")));
    }
}

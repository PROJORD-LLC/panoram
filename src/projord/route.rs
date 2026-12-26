//! Which AI answers a request, and the relay that carries it. Part of Projord's AI (mod.rs re-exports it).

#[allow(unused_imports)]
use super::*;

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
pub(super) static OWN_MODEL_ON: AtomicBool = AtomicBool::new(true);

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
pub(super) fn place_before(before: Option<&str>, base: &[Route]) -> usize {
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
pub(super) const MOST_EXPLORE: f32 = 0.5;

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
pub(super) fn parse_places(v: &Value) -> Option<([Option<String>; 3], u64)> {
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
pub(super) fn parse_explore(v: &Value) -> [f32; 3] {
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
    explores_with(share, OWN_MODEL_ON.load(Ordering::Relaxed), crate::tester::joined() && !crate::tester::paused() && !crate::tester::account_held(), draw())
}

pub(super) fn explores_with(share: f32, own: bool, member: bool, draw: f32) -> bool {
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

/// The settings for one relay model. Every slot names it, so each code path (router, question,
/// task) uses it whatever it asks for.
pub fn settings_for(r: Route) -> RunSettings {
    RunSettings {
        provider: r.provider,
        agent_model: r.model.to_string(),
        fast_model: Some(r.model.to_string()),
        router_model: r.model.to_string(),
        projord: true,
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

pub(super) const NOT_SIGNED_IN: &str = "You're no longer signed in to your Projord account.";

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
pub(super) const ACCOUNTS_PAGES: &str = "https://accounts.projord.com/"; // gate: compares an address

/// The relay's address for a service and model: `/api/ai/<service>/...`, then that service's
/// own path.
pub fn relay_url(provider: Provider, model: &str) -> String {
    match provider {
        Provider::Gemini => format!("{ACCOUNTS_URL}/api/ai/gemini/{model}:generateContent"),
        Provider::Anthropic => format!("{ACCOUNTS_URL}/api/ai/anthropic/v1/messages"),
        Provider::OpenAI => format!("{ACCOUNTS_URL}/api/ai/openai/v1/responses"),
        Provider::Projord => format!("{ACCOUNTS_URL}/api/ai/projord/v1/chat/completions"),
    }
}

/// The relay's address and headers for a request to `provider`, with the person's Projord sign-in.
pub fn relay(provider: Provider, model: &str) -> Result<(String, Vec<(String, String)>)> {
    let url = relay_url(provider, model);
    crate::gate::check(&url)?;
    let token = crate::account::access_token()?.ok_or_else(|| anyhow!("{NOT_SIGNED_IN} Sign in again."))?;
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

pub(super) fn task_id() -> Option<String> {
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

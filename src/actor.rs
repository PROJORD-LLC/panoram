//! Who did each step: the person, or Pano acting for a model, a learned skill or a rule.
//!
//! The Training Program records the keys and mouse while Panoram is awake, and Panoram's own
//! hands use the same keyboard and mouse. So every input Panoram sends is stamped at the source,
//! and every recorded frame says who acted:
//!
//! - `person`: the person at the computer (any input that isn't Panoram's);
//! - `pano:projord:<model>`: Panoram acting for one of Projord's models (the one that answered);
//! - `pano:own:<service>:<model>`: Panoram acting for the person's own AI (own_ai.rs), never used
//!   to train Projord's models;
//! - `pano:skill:<program>`: one of Panoram's own learned models playing a program, with
//!   `@<version>` after it when the model has versions (`pano:skill:projord-game@20261229114551`);
//!   recordings made before that name the program alone, and readers take both;
//! - `pano:rule`: Panoram on its own, with no model (direct commands, its own checks).
//!
//! Every step is recorded with who did it: with how each request ended, Pano's steps are what
//! Projord's models learn from. (Recordings from versions that used other companies' models name
//! those companies here, and projord-ai's trainer leaves those steps out: pano_train/actors.py.)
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

/// Who Panoram is acting for right now: a stack per task's lane (lanes.rs), innermost last (a
/// task's model, then a learned skill it hands over to). Entries are (id, lane, actor).
static ACTING: Mutex<Vec<(u64, u64, String)>> = Mutex::new(Vec::new());
static NEXT: AtomicU64 = AtomicU64::new(1);

/// While held, Panoram's input is `actor`'s.
pub struct Acting(u64);

pub fn acting(actor: impl Into<String>) -> Acting {
    let id = NEXT.fetch_add(1, Ordering::Relaxed);
    if let Ok(mut a) = ACTING.lock() {
        a.push((id, crate::lanes::here().unwrap_or(0), actor.into()));
    }
    Acting(id)
}

impl Acting {
    /// The model changed partway (a stronger one took over, or another company's): the same
    /// scope, a new actor.
    pub fn set(&self, actor: impl Into<String>) {
        let actor = actor.into();
        if let Ok(mut a) = ACTING.lock() {
            if let Some(e) = a.iter_mut().find(|(i, _, _)| *i == self.0) {
                e.2 = actor.clone();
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
            a.retain(|(i, _, _)| *i != self.0);
        }
    }
}

/// Who Panoram is acting for, if anyone: this thread's task's actor; on a thread with no task (the
/// input hook classifying an event), the actor of the task holding the keyboard and mouse, whose
/// input it is (plan AA), else the newest.
pub fn current() -> Option<String> {
    let a = ACTING.lock().ok()?;
    let lane = crate::lanes::here().or_else(|| crate::lanes::holder(&crate::lanes::Thing::Keyboard));
    lane.and_then(|l| a.iter().rev().find(|(_, k, _)| *k == l))
        .or_else(|| a.last())
        .map(|(_, _, actor)| actor.clone())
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

/// The actor for one of Projord's models Panoram acts for.
pub fn for_model(model: &str) -> String {
    format!("pano:projord:{}", model.trim())
}

/// The actor for the person's own AI (own_ai.rs): its service and model. Steps it took are kept
/// apart, and never train Projord's models.
pub fn for_own(own: &crate::own_ai::Own) -> String {
    format!("pano:own:{}:{}", own.kind.id(), own.model.trim())
}

/// The actor for a session's settings.
pub fn for_settings(s: &crate::config::RunSettings) -> String {
    match &s.own {
        Some(own) => for_own(own),
        None => for_model(&s.model),
    }
}

/// The actor for one of Panoram's learned models.
pub fn for_skill(program: &str) -> String {
    format!("pano:skill:{}", crate::skill::slug(program))
}

/// The actor for one version of one of Panoram's learned models: which version played is kept
/// with each step, so the trainer can tell its own steps apart from an older version's.
pub fn for_skill_version(program: &str, version: u64) -> String {
    format!("{}@{version}", for_skill(program))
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
    /// The lane it ran in (plan AA, lanes.rs), when tasks run side by side: steps and signs are
    /// the lane's own. None for a task outside a lane.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub lane: Option<u64>,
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

/// Notified when a task begins or ends, and when Pano is turned off (eyes.rs watches the screen
/// only while a task runs).
pub static TASKS_CHANGED: crate::waits::Signal = crate::waits::Signal::new();

/// Whether any task is running now, on any lane.
pub fn any_running() -> bool {
    RUNNING.load(Ordering::SeqCst) != 0
}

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
            lane: crate::lanes::here(),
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
    TASKS_CHANGED.notify();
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

/// The request being worked on now, if any: this thread's lane's (plan AA); on a thread with no
/// lane (the input hook, the recorder), the lane's holding the keyboard and mouse, else the newest.
pub fn running_task() -> Option<u64> {
    let lane = crate::lanes::here().or_else(|| crate::lanes::holder(&crate::lanes::Thing::Keyboard));
    if let Some(lane) = lane {
        let found = TASKS.lock().ok().and_then(|t| t.iter().rev().find(|t| t.lane == Some(lane) && t.ended.is_none()).map(|t| t.id));
        if found.is_some() {
            return found;
        }
    }
    Some(RUNNING.load(Ordering::SeqCst)).filter(|i| *i != 0)
}

/// A request ended, and how.
pub fn task_end(id: u64, outcome: &str) {
    with_task(id, |t| {
        t.ended_unix_ms = Some(unix_ms());
        t.ended = Some(Instant::now());
        t.outcome = Some(outcome.to_string());
    });
    // Another task still running side by side becomes the newest (plan AA).
    let newest = TASKS.lock().ok().and_then(|t| t.iter().rev().find(|t| t.ended.is_none()).map(|t| t.id)).unwrap_or(0);
    let _ = RUNNING.compare_exchange(id, newest, Ordering::SeqCst, Ordering::SeqCst);
    TASKS_CHANGED.notify();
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

    #[test]
    fn names_actors() {
        assert_eq!(for_model(crate::projord::OWN_MODEL), format!("pano:projord:{}", crate::projord::OWN_MODEL));
        assert_eq!(for_settings(&crate::projord::settings()), for_model(crate::projord::OWN_MODEL));
        assert_eq!(for_skill("Minecraft"), "pano:skill:minecraft");
        assert_eq!(for_skill_version("projord-game", 20261229114551), "pano:skill:projord-game@20261229114551");
        let own = crate::own_ai::Own { kind: crate::own_ai::Kind::Local, base: "http://127.0.0.1:11434/v1".into(), model: "mistral:7b".into(), fast: None };
        let s = crate::config::RunSettings { model: own.model.clone(), projord: false, own: Some(own) };
        assert_eq!(for_settings(&s), "pano:own:local:mistral:7b");
    }

    #[test]
    fn tells_pano_from_the_person() {
        let model = Some("pano:projord:projord-lite".to_string());
        // Stamped: Pano's, for whoever it acts for (its own rule when nobody).
        assert_eq!(classify_with(STAMP, true, false, model.clone()), "pano:projord:projord-lite");
        assert_eq!(classify_with(STAMP, true, false, None), RULE);
        // Another program's injected input, while Pano isn't sending: the person's (a remote tool).
        assert_eq!(classify_with(100, true, false, model.clone()), PERSON);
        // Injected with no stamp while Pano sends (pen, touch): Pano's.
        assert_eq!(classify_with(0, true, true, model.clone()), "pano:projord:projord-lite");
        // A real keyboard or mouse is always the person, even while Pano sends.
        assert_eq!(classify_with(0, false, true, model), PERSON);
    }

    #[test]
    fn scopes_nest_and_end() {
        let outer = acting("pano:projord:projord-lite");
        {
            let _inner = acting("pano:skill:minecraft");
            assert_eq!(current().as_deref(), Some("pano:skill:minecraft"));
        }
        assert_eq!(current().as_deref(), Some("pano:projord:projord-lite"));
        outer.set("pano:projord:projord-standard");
        assert_eq!(current().as_deref(), Some("pano:projord:projord-standard"));
        drop(outer);
    }

    #[test]
    fn tasks_keep_request_and_outcome() {
        let id = task_begin("close the other tabs", Some("pano:projord:projord-lite"));
        note_task_actor(id, "pano:projord:projord-standard");
        note_said_no();
        task_end(id, "taken_over");
        assert_eq!(correcting(), Some(id));
        person_acted(true);
        let now = unix_ms();
        let t = tasks_between(now - 1000, now).into_iter().find(|t| t.id == id).expect("task");
        assert_eq!(t.request, "close the other tabs");
        assert_eq!(t.actors, vec!["pano:projord:projord-lite", "pano:projord:projord-standard"]);
        assert_eq!(t.outcome.as_deref(), Some("taken_over"));
        assert_eq!(t.said_no, 1);
        assert!(t.person_undid && t.person_redid);
    }
}

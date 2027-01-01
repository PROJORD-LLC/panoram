//! What members say to Pano, kept as text for the Training Program (owner, Dec 22, 2026): every
//! sentence heard while a member is in the program, Panoram is awake and recording isn't paused,
//! with what Panoram made of it and what happened next, so Projord's models (Gate, the router
//! above all) learn from real use. The sentences keep no sound; from Training Terms version
//! [`super::TURN_CLIPS_TERMS`], short clips at the pauses in them go in pause clips recordings
//! (turn_clips.rs), kept only with a sentence kept here with its words.
//!
//! Each sentence ([`Said`]) has the words as heard (and as first heard, when one of Panoram's
//! learned fixes changed them: heard_fixes.rs), when, the program in front and the screen
//! recording being made then (if any), who decided what it was (crate::actor: `pano:rule` for
//! Panoram's own phrases, else the router's model) and what it decided, what Pano did (answered,
//! looked something up, started a task, handled a control on the computer, ignored it), how that
//! ended, and whether the member corrected it straight after ("no, I meant…", or saying it again
//! in other words). For members who agreed to Training Terms that list them
//! ([`super::SIGNALS_TERMS`]), it also has its [`Signals`]: what Panoram worked out about the
//! sound beyond the words, as the router on this computer reads them. Pano's reply is kept only when Projord's own model or a model on this
//! computer wrote it; otherwise only that there was one, and whose (Training Terms §4).
//!
//! The screen recording's privacy rules carry over ([`Front`], set by the recorder each turn):
//! - never kept: while paused, asleep or off; with a password field or password manager, a
//!   sign-in or security prompt or a private window in front; or a program the member blocked;
//! - kept without its words (`hidden`): said with a mail, messaging or money program or site in
//!   front (the words could be what's typed there), about the member's or Pano's name (those stay
//!   on this computer), and the voice print, as in usage data;
//! - at most [`MAX_DAY`] sentences a day.
//!
//! Sentences go into recordings of their own, "conversation" recordings: program "Panoram", no
//! pictures, only a sealed meta.json listing them (`said`). One is made every [`EVERY`], or at
//! [`MAX_EACH`] sentences, pausing or closing; a sentence waits [`SETTLE`] first so its reply and
//! any correction are in, and up to [`HOLD`] for a task it started to end. They upload, list and
//! delete like any recording, and leaving deletes them with the rest.
//!
//! Until then, the sentences waiting are on the disk too, as they're said and as what came of
//! them changes ([`STAGED`]: a conversation recording's sealed meta.json and listing, sealed for
//! Projord like any other, rewritten whole each time). When Panoram ends suddenly, the next start
//! makes that a conversation recording as it stood, and sends it.

use serde::Serialize;
use serde_json::{json, Value};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use crate::lock;

/// Version of the `said` fields. 2: a task also has how long it took and how many steps it
/// took and failed (what usage data recorded, merged into the Training Program, Dec 23, 2026).
/// 3: the tone in effect, the moment, a tone set, and the member's reaction to the reply.
/// 4: the signals (Training Terms version [`super::SIGNALS_TERMS`] and later).
/// 5: no tone tag and no tone set (Pano's tone is learned from reactions, tone.rs); no
/// `tone_changed` reaction.
pub const VERSION: u32 = 5;
/// Sentences kept a day.
pub const MAX_DAY: u32 = 1000;
/// Most sentences in one conversation recording.
pub const MAX_EACH: usize = 200;
/// A conversation recording is made at least this often while sentences wait.
pub const EVERY: Duration = Duration::from_secs(10 * 60);
/// A sentence waits this long before it's put in a recording, for its reply and a correction.
pub const SETTLE: Duration = Duration::from_secs(60);
/// A sentence whose task is still running waits up to this long for it to end.
pub const HOLD: Duration = Duration::from_secs(30 * 60);
/// A sentence this soon after the one before can correct it, or react to its reply.
pub const CORRECTION: Duration = Duration::from_secs(20);
/// A reply that asked something and got no answer this long after is `ignored`.
pub const NO_ANSWER: Duration = Duration::from_secs(20);
/// The folder, in the Training Program's, holding the sentences waiting to go in a recording
/// (its name has a dot, so it's never taken for a recording itself).
pub const STAGED: &str = "said.pending";
/// What came of a waiting sentence is written to the disk at most this often (the sentence itself
/// at once).
const STAGE_EVERY: Duration = Duration::from_secs(1);
/// Longest words, reply and request kept, in characters.
const MAX_TEXT: usize = 1000;
const MAX_REPLY: usize = 4000;

/// What's in front, as the Training Program's recorder last saw it (tester.rs record_loop).
#[derive(Clone, Debug, Default, PartialEq)]
pub enum Front {
    /// Nothing may be kept: no recorder running, a password field or manager, a sign-in prompt, a
    /// private window, a blocked program, a test run.
    #[default]
    Never,
    /// Recording is paused, or Panoram is asleep.
    Paused,
    /// Panoram itself, or no window: kept, under program "Panoram".
    Panoram,
    /// A program: its name, the screen recording being made of it (if any), and whether it's a
    /// mail, messaging or money window (censor::Place's name), whose sentences keep no words.
    Program { program: String, clip: Option<String>, place: Option<&'static str> },
}

static FRONT: Mutex<Front> = Mutex::new(Front::Never);

/// The recorder's view of what's in front, each turn.
#[cfg_attr(not(windows), allow(dead_code))]
pub(crate) fn set_front(f: Front) {
    let mut g = FRONT.lock().unwrap_or_else(|e| e.into_inner());
    if *g != f {
        *g = f;
    }
}

fn front() -> Front {
    FRONT.lock().map(|f| f.clone()).unwrap_or_default()
}

/// What's in front now, as the recorder last saw it (turn_clips.rs).
pub(crate) fn front_now() -> Front {
    front()
}

/// One sentence and what came of it.
#[derive(Clone, Debug, Serialize)]
pub struct Said {
    pub id: u64,
    pub t_unix_ms: i64,
    /// The words, after Panoram's learned fixes. None when `hidden`.
    pub text: Option<String>,
    /// The words as first heard, when a learned fix changed them.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub heard: Option<String>,
    /// Why the words aren't kept: "mail", "chat" or "bank" (in front), "name", "voiceprint".
    #[serde(skip_serializing_if = "Option::is_none")]
    pub hidden: Option<String>,
    /// The program in front ("Panoram" for Panoram itself or no window).
    pub program: String,
    /// The screen recording being made of it then.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub clip: Option<String>,
    /// A task was running.
    pub busy: bool,
    /// What Panoram did with it (the route engine.rs gives [`decided`]).
    pub route: String,
    /// Who decided what it was (crate::actor).
    pub decided_by: String,
    /// The router's decision, in the router's own fields (intent, effort, topic, request, aside,
    /// web, about_pano); None when Panoram's own phrases decided.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub decision: Option<Value>,
    /// ignored, answered, looked_up, task, control, stop, sleep, refused, error.
    pub answer: String,
    /// done, stopped, said_no, undone, took_over, interrupted, error, refused; None while unknown
    /// or for something ignored.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub outcome: Option<String>,
    /// The task it started (crate::actor's id), with its outcome as actor.rs records it.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub task: Option<Value>,
    /// Pano answered in words.
    pub replied: bool,
    /// Whose model wrote the reply ("unknown" when Panoram can't tell).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reply_by: Option<String>,
    /// The reply, only when Projord's own model or a model on this computer wrote it.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reply: Option<String>,
    /// The sentence before, which this one corrects.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub corrects: Option<u64>,
    /// The sentence after, which corrects this one.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub corrected_by: Option<u64>,
    /// The moment given to the main model with its reply (tone.rs `Moment`).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub moment: Option<String>,
    /// What the member did right after Pano's reply (tone.rs `Reaction`).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reaction: Option<String>,
    /// What Panoram knew about the sound beyond the words; only for members who agreed to
    /// Training Terms that list it.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub signals: Option<Signals>,
    /// The reply ended in a question.
    #[serde(skip)]
    asked: bool,
    #[serde(skip)]
    at: Option<Instant>,
    #[serde(skip)]
    task_id: Option<u64>,
    #[serde(skip)]
    task_reply: Option<String>,
    /// The task's steps, and how many of them failed.
    #[serde(skip)]
    task_steps: Option<(u32, u32)>,
    #[serde(skip)]
    words: String,
}

static SAID: Mutex<Vec<Said>> = Mutex::new(Vec::new());
static NEXT: AtomicU64 = AtomicU64::new(1);
/// The words as first heard and after the learned fixes, for the sentence being handled.
static HEARD: Mutex<Option<(String, String)>> = Mutex::new(None);
/// The router's decision on the sentence being handled.
static ROUTED: Mutex<Option<Routed>> = Mutex::new(None);
/// The last sentence kept, for linking its reply or task.
static LAST: AtomicU64 = AtomicU64::new(0);
/// A waiting sentence changed since the sentences were last written to the disk, and when that was.
static DIRTY: AtomicBool = AtomicBool::new(false);
static STAGED_AT: Mutex<Option<Instant>> = Mutex::new(None);
/// One writer of the waiting sentences at a time.
static STAGING: Mutex<()> = Mutex::new(());

/// A sentence's signals, in the steps the router on this computer reads them
/// (local_router.rs `Signals`; projord-ai's gate and local_router/train.py turn them back into the
/// same features). The voice print's result only, never the voice print; no sound and no level in
/// decibels.
#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct Signals {
    /// The voice print said it was the member's voice (true) or someone else's (false); None
    /// with the voice print off.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub voice: Option<bool>,
    /// Another voice was heard in the minute before.
    pub other_recent: bool,
    /// The computer was playing sound; None when Panoram can't hear the computer's own sound.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub computer_sound: Option<bool>,
    /// Time since Pano last spoke or acted: "5", "30", "300" (under that many seconds) or "long".
    #[serde(skip_serializing_if = "Option::is_none")]
    pub since_pano: Option<&'static str>,
    /// Loudness against how loud the member usually speaks to Pano: "low", "mid" or "high".
    #[serde(skip_serializing_if = "Option::is_none")]
    pub loudness: Option<&'static str>,
}

impl Signals {
    pub fn of(s: &crate::local_router::Signals) -> Signals {
        Signals {
            voice: s.voice,
            other_recent: s.other_recent,
            computer_sound: s.computer_sound,
            since_pano: s.since_pano_s.map(crate::local_router::since_step),
            loudness: s.loudness.map(crate::local_router::loud_step),
        }
    }
}

/// The signals of the sentence being handled (engine.rs), and when they were worked out.
static SIGNALS: Mutex<Option<(Instant, Signals)>> = Mutex::new(None);

/// What Panoram worked out about the sentence being handled, beyond its words (engine.rs).
pub fn signals(s: &crate::local_router::Signals) {
    if let Ok(mut g) = SIGNALS.lock() {
        *g = Some((Instant::now(), Signals::of(s)));
    }
    if let Ok(mut t) = TALKED_OVER.lock() {
        *t = s.talked_over.then(Instant::now);
    }
}

/// The sentence being handled stopped Pano's voice (local_router.rs `Signals::talked_over`), and
/// when that was known. By the time the sentence is decided Pano has gone quiet, so its voice
/// being heard then never showed the reply was cut off: no said turn carried a reaction.
static TALKED_OVER: Mutex<Option<Instant>> = Mutex::new(None);

/// Whether the sentence being handled was said over Pano's voice: still speaking, or stopped by it.
fn over_pano(speaking_now: bool) -> bool {
    let stopped = TALKED_OVER.lock().ok().and_then(|mut t| t.take()).is_some_and(|at| at.elapsed() < Duration::from_secs(30));
    speaking_now || stopped
}

#[derive(Clone, Debug)]
struct Routed {
    at: Instant,
    by: String,
    decision: Value,
    /// What was said, when the router handed back one of Pano's control phrases in its place.
    original: String,
}

/// A learned fix changed what was heard (ears.rs).
pub fn heard_as(heard: &str, fixed: &str) {
    if let Ok(mut h) = HEARD.lock() {
        *h = Some((heard.to_string(), fixed.to_string()));
    }
}

/// The router decided what `said` was (engine.rs), with `by`'s model.
pub fn router(said: &str, intent: &crate::router::Intent, new_topic: bool, by: Option<&str>) {
    let decision = decision(intent, new_topic);
    if let Ok(mut r) = ROUTED.lock() {
        *r = Some(Routed { at: Instant::now(), by: by.unwrap_or("pano:unknown").to_string(), decision, original: said.to_string() });
    }
}

/// The router's decision in its own fields (projord-ai's gate/common.py canonical_answer).
pub(crate) fn decision(intent: &crate::router::Intent, new_topic: bool) -> Value {
    use crate::router::Intent;
    let topic = if new_topic { "new" } else { "same" };
    match intent {
        Intent::Command(r, quick) => {
            json!({ "intent": "command", "effort": if *quick { "quick" } else { "complex" }, "topic": topic, "request": r, "aside": false })
        }
        Intent::Question(q) => json!({ "intent": "command", "effort": "quick", "topic": topic, "request": q.text, "aside": true,
            "web": q.web, "about_pano": q.about_pano }),
        Intent::Stop => json!({ "intent": "stop" }),
        Intent::Chat(_) => json!({ "intent": "chat", "topic": topic }),
        Intent::Training(w) => json!({ "intent": "training", "topic": topic, "request": w }),
        // The name stays on this computer.
        Intent::Name(..) => json!({ "intent": "name", "topic": topic }),
        Intent::Pano(p) => json!({ "intent": "pano", "topic": topic, "request": p }),
        Intent::Ignore => json!({ "intent": "ignore" }),
    }
}

/// Something new was said: a router decision still waiting belongs to nothing.
pub fn forget_routed() {
    if let Ok(mut r) = ROUTED.lock() {
        *r = None;
    }
}

/// Whether sentences are kept now, and what's in front if so.
fn keeping() -> Option<Front> {
    if super::test_only().is_some() || !super::joined() || !super::terms_current() || super::paused() || super::account_held() || super::asleep() || !lock::ready() {
        return None;
    }
    if super::with(false, |s| s.as_ref().is_none_or(|s| s.refused.is_some() || s.said >= MAX_DAY)) {
        return None;
    }
    match front() {
        Front::Never | Front::Paused => None,
        f => Some(f),
    }
}

/// What was heard was handled (engine.rs, called once for each): kept if the member's
/// sentences are being kept now. `route` says what Panoram did; `detail` is the request a task
/// was started with. Returns the sentence's id.
pub fn decided(text: &str, route: &str, detail: Option<&str>) -> Option<u64> {
    LAST.store(0, Ordering::SeqCst);
    let routed = ROUTED.lock().ok().and_then(|mut r| r.take()).filter(|r| r.at.elapsed() < Duration::from_secs(30));
    let heard = HEARD.lock().ok().and_then(|mut h| h.take());
    let signals = SIGNALS.lock().ok().and_then(|mut g| g.take()).filter(|(at, _)| at.elapsed() < Duration::from_secs(30)).map(|(_, s)| s);
    let speaking = over_pano(crate::voice::speaking_now());
    // Pano learns the person's tone from how they react to its replies, whether or not they're in
    // the Training Program (tone.rs).
    crate::tone::heard(text, speaking);
    let Some(front) = keeping() else {
        super::turn_clips::decided(None, route);
        return None;
    };
    let _ = detail;
    let busy = crate::actor::running_task().is_some();
    let now = chrono::Utc::now().timestamp_millis();
    let mut s = make(text, heard, route, routed, &front, busy, now);
    // A sentence kept without its words keeps no signals either: it can't teach the router, and
    // for one about a name or the voice print the Training Terms keep only that it was said.
    s.signals = signals.filter(|_| super::signals_agreed() && s.hidden.is_none());
    s.at = Some(Instant::now());
    let mut list = SAID.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(prev) = list.last_mut() {
        let soon = prev.at.is_some_and(|a| a.elapsed() < CORRECTION);
        if soon && corrects(prev, &s.words, crate::actor::correcting().is_some()) {
            prev.corrected_by = Some(s.id);
            s.corrects = Some(prev.id);
        }
        if soon {
            react(prev, &s.words, speaking);
        }
    }
    let id = s.id;
    super::turn_clips::decided(s.text.as_deref().filter(|_| s.hidden.is_none()).map(|t| (id, t)), route);
    list.push(s);
    drop(list);
    // Today's count is on the disk with it, so a sudden end doesn't reset it.
    super::with(true, |st| {
        if let Some(st) = st.as_mut() {
            st.said += 1;
        }
    });
    LAST.store(id, Ordering::SeqCst);
    stage();
    Some(id)
}

/// Notes on `prev` what the sentence `now` said right after its reply shows. `speaking`: Pano's
/// voice was still going when `now` was heard. The first reaction found stays.
fn react(prev: &mut Said, now: &str, speaking: bool) {
    if !(prev.replied || prev.task_reply.is_some()) || prev.reaction.is_some() {
        return;
    }
    let r = if prev.corrected_by.is_some() {
        Some(crate::tone::Reaction::ReAsked)
    } else if speaking {
        Some(crate::tone::Reaction::CutOff)
    } else if is_laughter(now) {
        Some(crate::tone::Reaction::Laughed)
    } else {
        None
    };
    prev.reaction = r.map(|r| r.tag().to_string());
}

/// Whether the words are only laughter, as speech recognition writes it ("haha", "(laughs)").
pub fn is_laughter(words: &str) -> bool {
    let lower = words.to_lowercase();
    let tokens: Vec<&str> = lower.split(|c: char| !c.is_alphabetic()).filter(|w| !w.is_empty()).collect();
    let repeats = |w: &str, unit: &str| {
        let core = w.trim_end_matches('h');
        core.len() >= 2 && core.len() % 2 == 0 && core.as_bytes().chunks(2).all(|c| c == unit.as_bytes())
    };
    let laugh = |w: &str| {
        repeats(w, "ha") || repeats(w, "he") || matches!(w, "lol" | "lmao" | "laughs" | "laughing" | "laughter" | "chuckles" | "chuckling")
    };
    let named = |w: &str| matches!(w, "lol" | "lmao" | "laughs" | "laughing" | "laughter" | "chuckles" | "chuckling");
    // "ha" or "hah" alone is a word of its own; laughter has at least two beats.
    let beats: usize = tokens.iter().map(|w| w.trim_end_matches('h').len() / 2).sum();
    !tokens.is_empty() && tokens.iter().all(|w| laugh(*w)) && (beats >= 2 || tokens.iter().any(|w| named(*w)))
}

/// Replies that asked something and got no answer within [`NO_ANSWER`] become `ignored`.
fn mark_ignored(list: &mut [Said]) {
    for i in 0..list.len() {
        let next_at = list.get(i + 1).and_then(|n| n.at);
        let s = &mut list[i];
        if !s.asked || s.reaction.is_some() {
            continue;
        }
        let Some(at) = s.at else { continue };
        let answered = next_at.is_some_and(|n| n.saturating_duration_since(at) < NO_ANSWER);
        if !answered && (next_at.is_some() || at.elapsed() >= NO_ANSWER) {
            s.reaction = Some(crate::tone::Reaction::Ignored.tag().to_string());
        }
    }
}

/// The last sentence kept, if any.
pub fn last() -> Option<u64> {
    Some(LAST.load(Ordering::SeqCst)).filter(|i| *i != 0)
}

fn with_said(id: u64, f: impl FnOnce(&mut Said)) {
    if let Ok(mut list) = SAID.lock() {
        if let Some(s) = list.iter_mut().find(|s| s.id == id) {
            f(s);
            DIRTY.store(true, Ordering::Relaxed);
        }
    }
}

/// The task sentence `id` started (crate::actor's task id).
pub fn task(id: Option<u64>, task_id: u64) {
    if let Some(id) = id {
        with_said(id, |s| s.task_id = Some(task_id));
    }
}

/// The task's reply when it ended: kept with the sentence if every model that acted on the task
/// may be trained on (checked when the recording is made).
pub fn task_reply(id: Option<u64>, summary: &str) {
    if let Some(id) = id {
        // Replied from now on: what's said next is a reaction to it (react, mark_ignored), though
        // the reply is written in only when the sentence is kept (finish_tasks). Before, a task's
        // reply counted only then, so no task sentence ever got a reaction.
        with_said(id, |s| {
            s.task_reply = Some(summary.to_string());
            s.asked = summary.trim_end().ends_with('?');
        });
    }
}

/// How many steps the task sentence `id` started took, and how many failed (agent.rs's report).
pub fn task_steps(id: Option<u64>, actions: u32, failed: u32) {
    if let Some(id) = id {
        with_said(id, |s| s.task_steps = Some((actions.min(10_000), failed.min(10_000))));
    }
}

/// Pano answered sentence `id` in words. `by`: whose model wrote it, when Panoram knows.
pub fn reply(id: Option<u64>, text: &str, by: Option<&str>) {
    let Some(id) = id else { return };
    let moment = crate::tone::last_moment();
    with_said(id, |s| {
        s.replied = true;
        s.asked = text.trim_end().ends_with('?');
        s.moment = moment.map(str::to_string);
        s.reply_by = Some(by.unwrap_or("unknown").to_string());
        if s.hidden.is_none() {
            s.reply = Some(clip(text, MAX_REPLY));
        }
        if s.outcome.is_none() {
            s.outcome = Some("done".into());
        }
    });
}

/// Builds a sentence's record.
fn make(text: &str, heard: Option<(String, String)>, route: &str, routed: Option<Routed>, front: &Front, busy: bool, now_ms: i64) -> Said {
    // The router handed back one of Pano's control phrases: what was said is the original.
    let (words, routed) = match routed {
        Some(r) => (if r.decision["intent"] == "pano" { r.original.clone() } else { text.to_string() }, Some(r)),
        None => (text.to_string(), None),
    };
    let placeholder = words.starts_with('(') && words.ends_with(')');
    let (program, clip_id, place) = match front {
        Front::Program { program, clip, place } => (program.clone(), clip.clone(), *place),
        _ => ("Panoram".to_string(), None, None),
    };
    let hidden = if placeholder || matches!(route, "name" | "rename") {
        Some(if route == "rename" { "name".to_string() } else { route.to_string() })
    } else {
        place.map(str::to_string)
    };
    let heard = heard.filter(|(h, f)| *f == words && h != f).map(|(h, _)| clip(&h, MAX_TEXT));
    let (decided_by, mut decision) = match routed {
        Some(r) => (r.by, Some(r.decision)),
        None => (crate::actor::RULE.to_string(), None),
    };
    if hidden.is_some() {
        // The router's request repeats the words.
        if let Some(d) = decision.as_mut().and_then(Value::as_object_mut) {
            d.remove("request");
        }
    }
    let answer = answer_of(route, decision.as_ref());
    let outcome = match answer {
        "control" | "stop" | "sleep" => Some("done"),
        "refused" => Some("refused"),
        "error" => Some("error"),
        _ => None,
    };
    Said {
        id: NEXT.fetch_add(1, Ordering::Relaxed),
        t_unix_ms: now_ms,
        text: hidden.is_none().then(|| clip(&words, MAX_TEXT)),
        heard: heard.filter(|_| hidden.is_none()),
        hidden,
        program,
        clip: clip_id,
        busy,
        route: route.chars().take(32).collect(),
        decided_by,
        decision,
        answer: answer.to_string(),
        outcome: outcome.map(str::to_string),
        task: None,
        replied: false,
        reply_by: None,
        reply: None,
        corrects: None,
        corrected_by: None,
        moment: None,
        reaction: None,
        signals: None,
        asked: false,
        at: None,
        task_id: None,
        task_reply: None,
        task_steps: None,
        words,
    }
}

/// What Pano did, from what Panoram called it (engine.rs's telemetry routes).
fn answer_of(route: &str, decision: Option<&Value>) -> &'static str {
    match route {
        "ignore" => "ignored",
        "command" | "fast" | "follow_up" => "task",
        "question" if decision.is_some_and(|d| d["web"] == true) => "looked_up",
        "question" => "answered",
        // The router's own reply (the model on this computer); "show the chat" is a control.
        "chat" if decision.is_some() => "answered",
        "stop" => "stop",
        "sleep" => "sleep",
        "out_of_usage" | "free_limit" => "refused",
        "router_error" => "error",
        _ => "control",
    }
}

/// Whether `now` (the words just said) corrects `prev`, said a moment before: "no, I meant…",
/// "that's not what I said", or the same thing again in other words after Pano ignored it,
/// stopped, or was told no (`correcting`: actor::correcting).
fn corrects(prev: &Said, now: &str, correcting: bool) -> bool {
    if crate::heard_fixes::is_no(now) {
        return true;
    }
    if prev.answer == "ignored" || correcting || matches!(prev.outcome.as_deref(), Some("stopped" | "said_no" | "error")) {
        return overlap(&prev.words, now) >= 0.5;
    }
    false
}

/// The share of the shorter sentence's words that are in the other.
pub(crate) fn overlap(a: &str, b: &str) -> f64 {
    let words = |s: &str| -> Vec<String> {
        s.to_lowercase().split(|c: char| !c.is_alphanumeric() && c != '\'').filter(|w| w.len() > 1).map(str::to_string).collect()
    };
    let (a, b) = (words(a), words(b));
    let (short, long) = if a.len() <= b.len() { (&a, &b) } else { (&b, &a) };
    if short.is_empty() {
        return 0.0;
    }
    short.iter().filter(|w| long.contains(w)).count() as f64 / short.len() as f64
}

fn clip(s: &str, max: usize) -> String {
    s.trim().chars().take(max).collect()
}

/// How a task ended, in the sentence's words.
fn ended(t: &crate::actor::Task) -> Option<&'static str> {
    ended_as(t.outcome.as_deref()?, t.said_no, t.person_undid)
}

fn ended_as(out: &str, said_no: u32, person_undid: bool) -> Option<&'static str> {
    Some(if person_undid {
        "undone"
    } else if said_no > 0 && out != "done" {
        "said_no"
    } else {
        match out {
            "done" | "repeated" | "autoplayed" => "done",
            "stopped" => "stopped",
            "taken_over" => "took_over",
            "interrupted" => "interrupted",
            "out_of_usage" | "free_limit" => "refused",
            _ => "error",
        }
    })
}

/// Fills in each sentence's task: how it ended, and its reply when every model on it may be
/// trained on.
fn finish_tasks(list: &mut [Said]) {
    let (Some(from), Some(to)) = (list.iter().map(|s| s.t_unix_ms).min(), list.iter().map(|s| s.t_unix_ms).max()) else { return };
    let tasks = crate::actor::tasks_between(from - 1000, to + HOLD.as_millis() as i64);
    for s in list.iter_mut() {
        let Some(t) = s.task_id.and_then(|id| tasks.iter().find(|t| t.id == id)) else { continue };
        s.task = Some(task_json(t, s.task_steps));
        if let Some(e) = ended(t) {
            s.outcome = Some(e.to_string());
        }
        if let Some(summary) = s.task_reply.take() {
            s.replied = true;
            let by = match t.actors.as_slice() {
                [] => "unknown".to_string(),
                [one] => one.clone(),
                _ => "mixed".to_string(),
            };
            if s.hidden.is_none() {
                s.reply = Some(clip(&summary, MAX_REPLY));
            }
            s.reply_by = Some(by);
        }
    }
}

/// A sentence's task: how it ended, who acted, how long it took and how many steps it took and
/// failed.
fn task_json(t: &crate::actor::Task, steps: Option<(u32, u32)>) -> Value {
    let mut v = json!({
        "id": t.id,
        "outcome": t.outcome,
        "actors": t.actors,
        "said_no": t.said_no,
        "person_undid": t.person_undid,
        "person_redid": t.person_redid,
    });
    add_steps(&mut v, t.started_unix_ms, t.ended_unix_ms, steps);
    v
}

/// How long a task took (once it ended), and its steps (when the task reported them).
fn add_steps(v: &mut Value, started_ms: i64, ended_ms: Option<i64>, steps: Option<(u32, u32)>) {
    if let Some(end) = ended_ms {
        v["duration_ms"] = json!((end - started_ms).clamp(0, 86_400_000));
    }
    if let Some((actions, failed)) = steps {
        v["actions"] = json!(actions);
        v["failed_actions"] = json!(failed);
    }
}

/// Whether a sentence is ready to go in a recording.
fn ready(s: &Said, force: bool) -> bool {
    let age = s.at.map(|a| a.elapsed()).unwrap_or(HOLD);
    if force {
        return true;
    }
    if age < SETTLE {
        return false;
    }
    let running = s.task_id.is_some_and(|id| crate::actor::running_task() == Some(id));
    !running || age >= HOLD
}

/// Called by the recorder each turn: makes a conversation recording when one is due (every
/// [`EVERY`], at [`MAX_EACH`] sentences, or right away when paused or asleep).
#[cfg_attr(not(windows), allow(dead_code))]
pub(crate) fn tick(paused: bool) {
    super::turn_clips::tick(paused);
    if DIRTY.load(Ordering::Relaxed) && STAGED_AT.lock().map(|t| t.is_none_or(|t| t.elapsed() >= STAGE_EVERY)).unwrap_or(true) {
        stage();
    }
    let due = {
        let list = SAID.lock().unwrap_or_else(|e| e.into_inner());
        let Some(first) = list.first() else { return };
        paused || list.len() >= MAX_EACH || first.at.is_some_and(|a| a.elapsed() >= EVERY)
    };
    if due {
        flush(paused);
    }
}

/// Puts the sentences that are ready in a conversation recording (all of them with `force`).
pub(crate) fn flush(force: bool) {
    if force {
        super::turn_clips::flush(true);
    }
    let mut take: Vec<Said> = {
        let mut list = SAID.lock().unwrap_or_else(|e| e.into_inner());
        mark_ignored(&mut list);
        let (ready_now, wait): (Vec<Said>, Vec<Said>) = list.drain(..).partition(|s| ready(s, force));
        *list = wait;
        ready_now
    };
    if take.is_empty() {
        return;
    }
    // Not kept any more (left, or the terms changed): nothing is written.
    if !super::joined() || !super::terms_current() {
        stage();
        return;
    }
    finish_tasks(&mut take);
    // Sealed for Projord, or not kept at all.
    let to = match lock::To::projord() {
        Ok(to) => to,
        Err(e) => {
            crate::logs::append("train", &format!("couldn't keep {} sentences: {e:#}", take.len()));
            return;
        }
    };
    for part in take.chunks(MAX_EACH) {
        if let Err(e) = write(&super::folder(), part, &to) {
            crate::logs::append("train", &format!("couldn't keep {} sentences: {e:#}", part.len()));
        }
    }
    // Those in a recording now leave the ones waiting on the disk.
    stage();
    // Today's count is kept on disk.
    super::with(true, |_| {});
    super::forget_pending();
    super::UPLOAD_NOW.notify();
}

/// Forgets every sentence not yet in a recording (the member left), on the disk too.
pub(crate) fn clear() {
    super::turn_clips::clear();
    if let Ok(mut l) = SAID.lock() {
        l.clear();
    }
    {
        let _one = STAGING.lock().unwrap_or_else(|e| e.into_inner());
        let _ = std::fs::remove_dir_all(super::folder().join(STAGED));
    }
    if let Ok(mut r) = ROUTED.lock() {
        *r = None;
    }
    LAST.store(0, Ordering::SeqCst);
}

/// The description of a conversation recording.
pub(crate) fn meta(said: &[Said]) -> Value {
    let first = said.first().map(|s| s.t_unix_ms).unwrap_or(0);
    let started = chrono::DateTime::from_timestamp_millis(first).map(|t| t.with_timezone(&chrono::Local)).unwrap_or_else(chrono::Local::now);
    json!({
        "tester": true,
        "kind": "conversation",
        "program": "Panoram",
        "window_title": "",
        "started": started.to_rfc3339(),
        "started_unix_ms": first,
        "finished_unix": super::now_s(),
        "seconds_recorded": 0.0,
        "said_version": VERSION,
        "said": said,
        "actor_version": crate::actor::VERSION,
        "os": std::env::consts::OS,
        "panoram_version": env!("CARGO_PKG_VERSION"),
    })
}

/// Writes one conversation recording into `root`: its listing, then its sealed meta.json (named
/// last, so a folder with a meta.json is complete).
fn write(root: &std::path::Path, said: &[Said], to: &lock::To) -> anyhow::Result<std::path::PathBuf> {
    let meta = meta(said);
    let dir = root.join(new_id(root, said.first().map(|s| s.t_unix_ms).unwrap_or(0)));
    std::fs::create_dir_all(&dir)?;
    write_meta(&dir, &meta, to)?;
    Ok(dir)
}

/// A conversation recording's listing, then its sealed meta.json: written aside and then named,
/// so a meta.json there is always whole.
fn write_meta(dir: &std::path::Path, meta: &Value, to: &lock::To) -> anyhow::Result<()> {
    super::write_listing(dir, meta);
    lock::write_file(&dir.join("meta.part"), to, serde_json::to_string(meta)?.as_bytes())?;
    std::fs::rename(dir.join("meta.part"), dir.join("meta.json"))?;
    Ok(())
}

/// The next free name for a conversation recording that started at `started_ms`.
fn new_id(root: &std::path::Path, started_ms: i64) -> String {
    let started = chrono::DateTime::from_timestamp_millis(started_ms).map(|t| t.with_timezone(&chrono::Local)).unwrap_or_else(chrono::Local::now);
    let base = format!("{}-panoram-conversation", started.format("%Y%m%d-%H%M%S"));
    let mut id = base.clone();
    let mut n = 2;
    while root.join(&id).exists() {
        id = format!("{base}-{n}");
        n += 1;
    }
    id
}

/// Writes the sentences waiting to the disk, as a conversation recording would hold them now
/// (what's known of their replies, tasks and reactions so far), sealed for Projord; or removes
/// them there when none wait or they're no longer kept.
fn stage() {
    DIRTY.store(false, Ordering::Relaxed);
    if let Ok(mut t) = STAGED_AT.lock() {
        *t = Some(Instant::now());
    }
    let kept = super::joined() && super::terms_current();
    let to = lock::To::projord();
    let waiting: Vec<Said> = if kept { SAID.lock().map(|l| l.clone()).unwrap_or_default() } else { vec![] };
    let r = match to {
        Ok(to) => stage_in(&super::folder(), waiting, &to),
        Err(e) => Err(e),
    };
    if let Err(e) = r {
        crate::logs::append("train", &format!("couldn't write the sentences waiting: {e:#}"));
    }
}

fn stage_in(root: &std::path::Path, mut waiting: Vec<Said>, to: &lock::To) -> anyhow::Result<()> {
    let _one = STAGING.lock().unwrap_or_else(|e| e.into_inner());
    let dir = root.join(STAGED);
    if waiting.is_empty() {
        if dir.exists() {
            std::fs::remove_dir_all(&dir)?;
        }
        return Ok(());
    }
    mark_ignored(&mut waiting);
    finish_tasks(&mut waiting);
    waiting.truncate(MAX_EACH);
    std::fs::create_dir_all(&dir)?;
    write_meta(&dir, &meta(&waiting), to)
}

/// On start, before anything new is said: sentences left waiting when Panoram ended suddenly
/// become a conversation recording as they stood, and are sent; left, or under terms not agreed
/// to, they're removed.
pub(crate) fn recover(root: &std::path::Path) {
    let kept = super::joined() && super::terms_current();
    if let Some(id) = recover_in(root, kept) {
        crate::logs::append("train", &format!("kept the sentences said before Panoram ended suddenly, as {id}"));
        super::forget_pending();
        super::UPLOAD_NOW.notify();
    }
}

fn recover_in(root: &std::path::Path, kept: bool) -> Option<String> {
    let _one = STAGING.lock().unwrap_or_else(|e| e.into_inner());
    let dir = root.join(STAGED);
    if !dir.exists() {
        return None;
    }
    if !kept || !dir.join("meta.json").exists() {
        let _ = std::fs::remove_dir_all(&dir);
        return None;
    }
    let _ = std::fs::remove_file(dir.join("meta.part"));
    let started = std::fs::read_to_string(dir.join("list.json"))
        .ok()
        .and_then(|t| serde_json::from_str::<Value>(&t).ok())
        .and_then(|v| chrono::DateTime::parse_from_rfc3339(v["started"].as_str()?).ok())
        .map(|t| t.timestamp_millis())
        .unwrap_or_else(|| chrono::Utc::now().timestamp_millis());
    let id = new_id(root, started);
    match std::fs::rename(&dir, root.join(&id)) {
        Ok(()) => Some(id),
        Err(e) => {
            crate::logs::append("train", &format!("couldn't keep the sentences said before Panoram ended: {e:#}"));
            None
        }
    }
}

/// For tests elsewhere (tester.rs's sudden-end test): sentences kept and written as Panoram
/// does, into a folder and to a key of the test's own.
#[cfg(test)]
pub(crate) mod testing {
    use super::*;

    /// Keeps a sentence as [`decided`] does once it may be kept.
    pub fn keep(text: &str, route: &str) -> u64 {
        let mut s = make(text, None, route, None, &Front::Panoram, false, chrono::Utc::now().timestamp_millis());
        s.at = Some(Instant::now());
        let id = s.id;
        SAID.lock().unwrap().push(s);
        id
    }

    /// Writes the sentences waiting into `root`, as [`stage`] does into the Training Program's.
    pub fn stage_to(root: &std::path::Path, to: &lock::To) {
        let waiting = SAID.lock().unwrap().clone();
        stage_in(root, waiting, to).unwrap();
    }

    pub fn recover(root: &std::path::Path) -> Option<String> {
        recover_in(root, true)
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn laughter_is_told_apart() {
        for yes in ["haha", "Hahaha!", "ha ha", "(laughs)", "[Laughter]", "lol", "hehe", "hahah"] {
            assert!(super::is_laughter(yes), "{yes}");
        }
        for no in ["", "that's funny", "haha okay open Spotify", "ha", "hello", "hah"] {
            assert!(!super::is_laughter(no), "{no}");
        }
    }

    use super::*;
    use crate::router::Intent;

    fn routed(intent: Intent, by: &str, said: &str) -> Option<Routed> {
        Some(Routed { at: Instant::now(), by: by.into(), decision: decision(&intent, false), original: said.into() })
    }

    fn program(place: Option<&'static str>) -> Front {
        Front::Program { program: "Notepad".into(), clip: Some("20261222-101500-notepad".into()), place }
    }

    #[test]
    fn keeps_the_words_and_the_decision() {
        let s = make(
            "open the downloads folder",
            Some(("open the down loads folder".into(), "open the downloads folder".into())),
            "command",
            routed(Intent::Command("open the downloads folder".into(), true), "pano:projord:projord-auto", "open the downloads folder"),
            &program(None),
            false,
            1,
        );
        assert_eq!(s.text.as_deref(), Some("open the downloads folder"));
        assert_eq!(s.heard.as_deref(), Some("open the down loads folder"));
        assert_eq!(s.program, "Notepad");
        assert_eq!(s.clip.as_deref(), Some("20261222-101500-notepad"));
        assert_eq!(s.decided_by, "pano:projord:projord-auto");
        assert_eq!(s.decision.as_ref().unwrap()["effort"], "quick");
        assert_eq!(s.answer, "task");
        // Said with no program recording in front: under Panoram.
        let p = make("hi Pano", None, "chat", routed(Intent::Chat("Hi!".into()), "pano:local:open-4b", "hi Pano"), &Front::Panoram, false, 1);
        assert_eq!((p.program.as_str(), p.answer.as_str(), p.clip.as_deref()), ("Panoram", "answered", None));
        // Panoram's own phrases decided it.
        let r = make("turn off spoken replies", None, "voice_toggle", None, &Front::Panoram, false, 1);
        assert_eq!((r.decided_by.as_str(), r.answer.as_str(), r.outcome.as_deref()), (crate::actor::RULE, "control", Some("done")));
    }

    #[test]
    fn private_places_keep_no_words() {
        let s = make(
            "type see you at six",
            Some(("type sea you at six".into(), "type see you at six".into())),
            "command",
            routed(Intent::Command("type see you at six".into(), true), "pano:projord:projord-lite", "type see you at six"),
            &program(Some("chat")),
            false,
            1,
        );
        assert_eq!((s.text.as_deref(), s.heard.as_deref(), s.hidden.as_deref()), (None, None, Some("chat")));
        // The routing and what happened stay; the router's request, which repeats the words, goes.
        assert_eq!(s.decision.as_ref().unwrap()["intent"], "command");
        assert!(s.decision.as_ref().unwrap().get("request").is_none());
        let json = serde_json::to_string(&s).unwrap();
        assert!(!json.contains("six"), "{json}");
        // Names stay on this computer, as in usage data.
        let n = make("(about the user's name)", None, "name", None, &Front::Panoram, false, 1);
        assert_eq!((n.text.as_deref(), n.hidden.as_deref()), (None, Some("name")));
        let r = make("call yourself Max", None, "rename", None, &Front::Panoram, false, 1);
        assert_eq!((r.text.as_deref(), r.hidden.as_deref()), (None, Some("name")));
    }

    #[test]
    fn a_control_phrase_keeps_what_was_said() {
        // The router turned "could you quit talking out loud" into a control phrase, which went
        // round again: the sentence is what the member said.
        let s = make(
            "turn off spoken replies",
            None,
            "voice_toggle",
            routed(Intent::Pano("turn off spoken replies".into()), "pano:projord:projord-standard", "could you quit talking out loud"),
            &Front::Panoram,
            false,
            1,
        );
        assert_eq!(s.text.as_deref(), Some("could you quit talking out loud"));
        assert_eq!(s.decided_by, "pano:projord:projord-standard");
        assert_eq!(s.answer, "control");
    }

    #[test]
    fn corrections() {
        let prev = make("open spot if I", None, "ignore", None, &Front::Panoram, false, 1);
        assert!(corrects(&prev, "open Spotify", false));
        assert!(!corrects(&prev, "what's the weather", false));
        let task = make("close the tab", None, "command", None, &Front::Panoram, false, 1);
        assert!(corrects(&task, "no, I meant the window", false));
        assert!(!corrects(&task, "now open mail", false));
        assert!(corrects(&task, "close the other tab", true));
    }

    /// What usage data recorded about a task: how long it took, and its steps and failed steps.
    #[test]
    fn task_steps_and_time() {
        let mut v = json!({ "id": 1 });
        add_steps(&mut v, 1_000, Some(4_500), Some((7, 2)));
        assert_eq!((v["duration_ms"].as_i64(), v["actions"].as_u64(), v["failed_actions"].as_u64()), (Some(3_500), Some(7), Some(2)));
        // Still running, and no report: nothing made up.
        let mut w = json!({ "id": 2 });
        add_steps(&mut w, 1_000, None, None);
        assert!(w.get("duration_ms").is_none() && w.get("actions").is_none(), "{w}");
    }

    /// Signals are kept in the router's own steps, nothing finer: the voice print's result, never
    /// a level in decibels or the time to the second.
    #[test]
    fn signals_in_the_routers_steps() {
        let sig = crate::local_router::Signals { voice: Some(true), other_recent: false, computer_sound: Some(false), since_pano_s: Some(12.5), loudness: Some(-1), ring: None, talked_over: false, pitch: None };
        let mut s = make("open my mail", None, "command", None, &Front::Panoram, false, 1);
        assert_eq!(serde_json::to_value(&s).unwrap().get("signals"), None);
        s.signals = Some(Signals::of(&sig));
        let v = serde_json::to_value(&s).unwrap();
        assert_eq!(v["signals"], json!({ "voice": true, "other_recent": false, "computer_sound": false, "since_pano": "30", "loudness": "low" }));
        // The same steps the router reads (local_router.rs `describe`, what projord-ai reads back).
        assert_eq!(sig.describe(), "s:voice:yes s:computer_sound:no s:since_pano:30 s:loud:low");
        // A ring sounding stays in the local log's line only: the Training Terms list the
        // signals above, not this one.
        let rang = crate::local_router::Signals { ring: Some(crate::local_router::Ring { kind: "timer", for_s: 11.0 }), ..sig };
        assert_eq!(serde_json::to_value(Signals::of(&rang)).unwrap(), serde_json::to_value(Signals::of(&sig)).unwrap());
        assert!(rang.describe().ends_with("s:ringing:timer s:ringing_for:30"));
        // Said over Pano: in the local log, not in the recording, whose Terms list the signals above.
        let over = crate::local_router::Signals { talked_over: true, ..sig };
        assert_eq!(serde_json::to_value(Signals::of(&over)).unwrap(), serde_json::to_value(Signals::of(&sig)).unwrap());
        assert!(over.describe().ends_with("s:talked_over"));
        // Unknown parts are left out.
        let none = Signals::of(&crate::local_router::Signals::default());
        assert_eq!(serde_json::to_value(&none).unwrap(), json!({ "other_recent": false }));
        // The Training Program service keeps them from the same Training Terms version.
        let service = include_str!("../../cloud/tester/src/index.js");
        assert!(service.contains(&format!("export const SIGNALS_FROM = {};", super::super::SIGNALS_TERMS)), "SIGNALS_FROM in cloud/tester differs from SIGNALS_TERMS");
    }

    #[test]
    fn task_outcomes() {
        assert_eq!(ended_as("done", 0, false), Some("done"));
        assert_eq!(ended_as("done", 0, true), Some("undone"));
        assert_eq!(ended_as("stopped", 1, false), Some("said_no"));
        assert_eq!(ended_as("taken_over", 0, false), Some("took_over"));
        assert_eq!(ended_as("too_many_steps", 0, false), Some("error"));
    }

    /// A task's reply counts as a reply as soon as the task gives it, so what's said next reacts
    /// to it; a sentence said over Pano's voice that stopped it reacts as cutting it off, though
    /// Pano is quiet by the time it's decided.
    #[test]
    fn reactions_follow_task_replies_and_talk_over() {
        let mut task = make("open the downloads folder", None, "command", None, &Front::Panoram, false, 1_766_400_000_000);
        task.task_reply = Some("Opened it. Anything else?".into());
        react(&mut task, "haha", false);
        assert_eq!(task.reaction.as_deref(), Some(crate::tone::Reaction::Laughed.tag()));
        let mut quiet = make("what's the weather", None, "question", None, &Front::Panoram, false, 1_766_400_005_000);
        quiet.replied = true;
        *TALKED_OVER.lock().unwrap() = Some(Instant::now());
        let over = over_pano(false);
        react(&mut quiet, "no, tomorrow's", over);
        assert_eq!(quiet.reaction.as_deref(), Some(crate::tone::Reaction::CutOff.tag()));
        assert!(!over_pano(false), "taken once");
        let mut none = make("hi", None, "chat", None, &Front::Panoram, false, 1_766_400_009_000);
        react(&mut none, "haha", false);
        assert_eq!(none.reaction, None, "no reply yet, nothing to react to");
    }

    /// The sentences waiting are on the disk as they stand, sealed, and rewritten as they change;
    /// after a sudden end they become a conversation recording; left, they're removed.
    #[test]
    fn waiting_sentences_outlast_a_sudden_end() {
        let root = crate::user_dirs::fresh("said-staged");
        let key = lock::new_key().unwrap();
        let to = lock::To::Local(key);
        let read = |dir: &std::path::Path| -> Value { serde_json::from_slice(&lock::read_file(&dir.join("meta.json"), Some(&key)).unwrap()).unwrap() };
        let mut a = make("open the downloads folder", None, "command", None, &Front::Panoram, false, 1_766_400_000_000);
        a.at = Some(Instant::now());
        a.replied = true;
        a.reply = Some("Opened it.".into());
        let mut b = make("what's the weather", None, "question", None, &Front::Panoram, false, 1_766_400_005_000);
        b.at = Some(Instant::now());
        stage_in(&root, vec![a.clone(), b.clone()], &to).unwrap();
        let staged = root.join(STAGED);
        let files: Vec<String> = std::fs::read_dir(&staged).unwrap().flatten().map(|e| e.file_name().to_string_lossy().to_string()).collect();
        assert_eq!(files.len(), 2, "{files:?}");
        for f in &files {
            assert!(!String::from_utf8_lossy(&std::fs::read(staged.join(f)).unwrap()).contains("downloads"), "{f} can be read");
        }
        let m = read(&staged);
        assert_eq!((m["kind"].as_str(), m["said"].as_array().unwrap().len()), (Some("conversation"), 2));
        assert_eq!(m["said"][0]["reply"], "Opened it.");
        // The first went in a recording: only the second is left waiting.
        stage_in(&root, vec![b.clone()], &to).unwrap();
        assert_eq!(read(&staged)["said"][0]["text"], "what's the weather");
        // Panoram ended here: the next start makes it a recording of its own.
        let id = recover_in(&root, true).unwrap();
        assert!(id.ends_with("-panoram-conversation"), "{id}");
        assert!(!staged.exists());
        assert_eq!(read(&root.join(&id))["said"][0]["text"], "what's the weather");
        // A second one in the same second gets its own name.
        stage_in(&root, vec![b.clone()], &to).unwrap();
        assert_ne!(recover_in(&root, true).unwrap(), id);
        // Left the program (or terms not agreed to): removed, not kept.
        stage_in(&root, vec![b.clone()], &to).unwrap();
        assert_eq!(recover_in(&root, false), None);
        assert!(!staged.exists());
        // Cut off while first written (no meta.json yet): removed.
        std::fs::create_dir_all(&staged).unwrap();
        std::fs::write(staged.join("meta.part"), b"half").unwrap();
        assert_eq!(recover_in(&root, true), None);
        assert!(!staged.exists());
        // None waiting: nothing on the disk.
        stage_in(&root, vec![b], &to).unwrap();
        stage_in(&root, vec![], &to).unwrap();
        assert!(!staged.exists());
        assert_eq!(recover_in(&root, true), None);
    }

    /// A conversation recording is one sealed meta.json and its listing: nothing readable here
    /// but the program and time.
    #[test]
    fn written_sealed() {
        let root = std::env::temp_dir().join(format!("panoram-said-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        let mut s = make("open the secret plans", None, "command", None, &Front::Panoram, false, 1_766_400_000_000);
        s.reply = Some("Opened them.".into());
        let (to, key) = {
            let k = lock::new_key().unwrap();
            (lock::To::Local(k), k)
        };
        let dir = write(&root, &[s.clone()], &to).unwrap();
        let name = dir.file_name().unwrap().to_string_lossy().to_string();
        assert!(name.ends_with("-panoram-conversation"), "{name}");
        let files: Vec<String> = std::fs::read_dir(&dir).unwrap().flatten().map(|e| e.file_name().to_string_lossy().to_string()).collect();
        assert_eq!(files.len(), 2, "{files:?}");
        for f in &files {
            let bytes = std::fs::read(dir.join(f)).unwrap();
            assert!(!String::from_utf8_lossy(&bytes).contains("secret"), "{f} can be read");
        }
        let meta: Value = serde_json::from_slice(&lock::read_file(&dir.join("meta.json"), Some(&key)).unwrap()).unwrap();
        assert_eq!(meta["kind"], "conversation");
        assert_eq!(meta["program"], "Panoram");
        assert_eq!(meta["said"][0]["text"], "open the secret plans");
        // A second one in the same second gets its own folder.
        let again = write(&root, &[s], &to).unwrap();
        assert_ne!(again, dir);
        let _ = std::fs::remove_dir_all(&root);
    }
}

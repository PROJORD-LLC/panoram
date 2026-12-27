//! Pano's tone, learned from each person's conversations (owner, Dec 26, 2026): never set by
//! request or by hand, and with no fixed list of tones.
//!
//! - **Reactions** ([`heard`], [`replied`]): for everyone, Panoram works out by code what the
//!   person did right after each of Pano's replies, from the next sentence heard: said it again
//!   or corrected it (`re_asked`), spoke while Pano was still saying it (`cut_off`), only laughed
//!   (`laughed`), or left a question unanswered (`ignored`); anything else is no reaction. These
//!   are the signals the Training Program records too (tester/said.rs).
//! - **The learned profile** ([`Profile`]): the replies themselves, each with the reaction it drew,
//!   and how many replies drew each reaction. No tone labels: the replies are the examples, and the
//!   main model reads the style from them. Replies written by Panoram's own fixed lines, made in a
//!   moment, or made with a mail, messaging or money window in front aren't kept. Which examples
//!   stay is newest first, taking turns between the reactions, while their text fits in
//!   [`EXAMPLES_CHARS`] (the size every request carries); the counts are every reply's. These
//!   limits are sizes, not judgements: nothing weighs, scores or labels a reply.
//! - **Where it's kept**: `tone.json` here, and the Projord account as the Panoram setting `tone`
//!   (projord-accounts worker/settings.js), sealed there, through [`value`] and [`apply`]. Each
//!   computer counts under its own random key and the examples have ids, so values from several
//!   computers merge ([`merge`]) instead of one overwriting another: every computer signed in
//!   follows the same profile. A value from before (a tone tag and words) is dropped.
//! - **Moment** ([`moment`]): errors, money, deleted files and safety warnings, worked out by
//!   code from what Panoram knows.
//! - [`request_note`] gives the main model the profile and the moment on every request, as bare
//!   data; how it uses them is the model's instruction line `tone_line` (descriptions/messages,
//!   written by the open model through projord-ai `python -m steer write message tone_line`),
//!   empty until approved.

use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Mutex;
use std::time::{Duration, Instant};

/// The examples' text, together, at most this many characters: what each request carries.
pub const EXAMPLES_CHARS: usize = 3000;
/// One example's reply, at most this many characters (projord-accounts `TONE_REPLY_MAX`).
pub const REPLY_MAX: usize = 500;
/// Most examples kept (projord-accounts `TONE_EXAMPLES_MAX`).
pub const EXAMPLES_MAX: usize = 200;

/// What the person did right after one of Pano's replies, decided by code.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Reaction {
    /// The next sentence was only laughter.
    Laughed,
    /// Spoke while Pano was still saying the reply.
    CutOff,
    /// Said it again or corrected it.
    ReAsked,
    /// The reply asked something and no answer came in time.
    Ignored,
}

impl Reaction {
    pub const ALL: [Reaction; 4] = [Reaction::Laughed, Reaction::CutOff, Reaction::ReAsked, Reaction::Ignored];

    pub fn tag(self) -> &'static str {
        match self {
            Reaction::Laughed => "laughed",
            Reaction::CutOff => "cut_off",
            Reaction::ReAsked => "re_asked",
            Reaction::Ignored => "ignored",
        }
    }
}

/// How many replies one computer saw, and how many drew each reaction.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Counts {
    #[serde(default)]
    pub replies: u64,
    #[serde(default)]
    pub laughed: u64,
    #[serde(default)]
    pub cut_off: u64,
    #[serde(default)]
    pub re_asked: u64,
    #[serde(default)]
    pub ignored: u64,
}

impl Counts {
    fn of(&mut self, r: Reaction) -> &mut u64 {
        match r {
            Reaction::Laughed => &mut self.laughed,
            Reaction::CutOff => &mut self.cut_off,
            Reaction::ReAsked => &mut self.re_asked,
            Reaction::Ignored => &mut self.ignored,
        }
    }

    fn add(&mut self, o: &Counts) {
        self.replies += o.replies;
        self.laughed += o.laughed;
        self.cut_off += o.cut_off;
        self.re_asked += o.re_asked;
        self.ignored += o.ignored;
    }

    /// Each count the larger of the two: one computer's counts only grow.
    fn max(&mut self, o: &Counts) {
        self.replies = self.replies.max(o.replies);
        self.laughed = self.laughed.max(o.laughed);
        self.cut_off = self.cut_off.max(o.cut_off);
        self.re_asked = self.re_asked.max(o.re_asked);
        self.ignored = self.ignored.max(o.ignored);
    }
}

/// One of Pano's replies and the reaction it drew.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Example {
    /// The computer's key and its own number for the reply.
    pub id: String,
    /// When Pano replied, in milliseconds since 1970.
    pub at: i64,
    pub reaction: String,
    pub reply: String,
}

/// The learned profile: what the account keeps as setting `tone`.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Profile {
    /// Computer key → its counts.
    #[serde(default)]
    pub counts: BTreeMap<String, Counts>,
    /// Newest first.
    #[serde(default)]
    pub examples: Vec<Example>,
}

impl Profile {
    fn is_empty(&self) -> bool {
        self.counts.values().all(|c| *c == Counts::default()) && self.examples.is_empty()
    }

    fn total(&self) -> Counts {
        let mut t = Counts::default();
        for c in self.counts.values() {
            t.add(c);
        }
        t
    }
}

/// What `tone.json` holds.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
struct Kept {
    /// This computer's random key (not linked to anything else).
    #[serde(default)]
    device: String,
    /// The last number given to a reply here.
    #[serde(default)]
    seq: u64,
    #[serde(default)]
    profile: Profile,
}

/// A moment that overrides the tone.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Moment {
    Error,
    Money,
    Deleted,
    Safety,
}

impl Moment {
    pub fn tag(self) -> &'static str {
        match self {
            Moment::Error => "error",
            Moment::Money => "money",
            Moment::Deleted => "deleted",
            Moment::Safety => "safety",
        }
    }
}

/// How long a noted moment lasts.
const MOMENT_LASTS: Duration = Duration::from_secs(120);

static KEPT: Mutex<Option<Kept>> = Mutex::new(None);
static NOTED: Mutex<Option<(Moment, Instant)>> = Mutex::new(None);
/// The last moment given to the main model, for the Training Program's record of the reply.
static LAST_MOMENT: Mutex<Option<(Option<&'static str>, Instant)>> = Mutex::new(None);

/// The sentence last heard, and Pano's reply to it once there is one.
struct Turn {
    id: u64,
    words: String,
    at: Instant,
    reply: Option<Reply>,
}

struct Reply {
    text: String,
    at_ms: i64,
    asked: bool,
    /// May go in the profile: not Panoram's fixed lines, not in a moment, not with a mail,
    /// messaging or money window in front.
    learn: bool,
}

static TURN: Mutex<Option<Turn>> = Mutex::new(None);
static TURNS: AtomicU64 = AtomicU64::new(0);

fn path() -> std::path::PathBuf {
    crate::config::app_dir().join("tone.json")
}

fn with<T>(f: impl FnOnce(&mut Kept) -> T) -> T {
    let mut g = KEPT.lock().unwrap_or_else(|e| e.into_inner());
    let kept = g.get_or_insert_with(|| {
        // A file from before (a tone tag and words) reads as nothing kept.
        let mut k: Kept = std::fs::read_to_string(path()).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default();
        if k.device.is_empty() {
            k.device = uuid::Uuid::new_v4().simple().to_string()[..12].to_string();
        }
        k
    });
    f(kept)
}

fn save(k: &Kept) {
    let _ = std::fs::create_dir_all(crate::config::app_dir());
    if let Ok(text) = serde_json::to_string(k) {
        let _ = std::fs::write(path(), text);
    }
}

/// The profile kept.
pub fn current() -> Profile {
    with(|k| k.profile.clone())
}

/// The examples to keep: newest first, taking turns between the reactions, while their text fits
/// in [`EXAMPLES_CHARS`] (and at most [`EXAMPLES_MAX`] of them). Always in the same order for the same examples, so two computers holding
/// the same ones hold the same value.
fn select(all: Vec<Example>) -> Vec<Example> {
    let mut seen = BTreeSet::new();
    let mut all: Vec<Example> = all.into_iter().filter(|e| seen.insert(e.id.clone())).collect();
    all.sort_by(|a, b| b.at.cmp(&a.at).then_with(|| a.id.cmp(&b.id)));
    let mut queues: Vec<VecDeque<Example>> =
        Reaction::ALL.iter().map(|r| all.iter().filter(|e| e.reaction == r.tag()).cloned().collect()).collect();
    let (mut out, mut used) = (vec![], 0usize);
    loop {
        let mut took = false;
        for q in queues.iter_mut() {
            let Some(e) = q.front() else { continue };
            let n = e.reply.chars().count();
            if used + n > EXAMPLES_CHARS || out.len() >= EXAMPLES_MAX {
                q.clear();
                continue;
            }
            used += n;
            out.extend(q.pop_front());
            took = true;
        }
        if !took {
            break;
        }
    }
    out.sort_by(|a, b| b.at.cmp(&a.at).then_with(|| a.id.cmp(&b.id)));
    out
}

/// Two computers' profiles as one: each computer's counts the larger, the examples of both.
pub fn merge(a: &Profile, b: &Profile) -> Profile {
    let mut counts = a.counts.clone();
    for (key, c) in &b.counts {
        counts.entry(key.clone()).or_default().max(c);
    }
    Profile { counts, examples: select(a.examples.iter().chain(&b.examples).cloned().collect()) }
}

/// Adds one reply and the reaction it drew (None: no reaction) to `k`.
fn learn(k: &mut Kept, text: &str, at_ms: i64, reaction: Option<Reaction>) {
    let device = k.device.clone();
    let c = k.profile.counts.entry(device.clone()).or_default();
    c.replies += 1;
    let Some(r) = reaction else { return };
    *c.of(r) += 1;
    let reply: String = text.trim().replace(['<', '>'], "").chars().take(REPLY_MAX).collect();
    if reply.is_empty() {
        return;
    }
    k.seq += 1;
    let mut all = std::mem::take(&mut k.profile.examples);
    all.push(Example { id: format!("{device}-{}", k.seq), at: at_ms, reaction: r.tag().into(), reply });
    k.profile.examples = select(all);
}

/// What the next sentence shows about the reply before it. `soon`: it came within the time a
/// reaction counts; `corrected`: it says the reply's sentence again or corrects it; `speaking`:
/// Pano's voice was still going; `laughed`: it was only laughter; `asked`: the reply ended in a
/// question.
fn judge(soon: bool, corrected: bool, speaking: bool, laughed: bool, asked: bool) -> Option<Reaction> {
    if !soon {
        return asked.then_some(Reaction::Ignored);
    }
    if corrected {
        Some(Reaction::ReAsked)
    } else if speaking {
        Some(Reaction::CutOff)
    } else if laughed {
        Some(Reaction::Laughed)
    } else {
        None
    }
}

/// A sentence was heard (tester/said.rs `decided`, for everyone): the reply before it, if any,
/// is learned from with the reaction this sentence shows. Returns that reaction.
pub fn heard(words: &str, speaking: bool) -> Option<Reaction> {
    let id = TURNS.fetch_add(1, Ordering::SeqCst) + 1;
    let correcting = crate::actor::correcting().is_some();
    let (reply, r) = hear(&mut *TURN.lock().ok()?, id, words, Instant::now(), speaking, correcting)?;
    if reply.learn {
        with(|k| {
            learn(k, &reply.text, reply.at_ms, r);
            save(k);
        });
    }
    r
}

/// [`heard`] on `turn`: the new sentence takes its place, and the reply to the one before comes
/// back with the reaction it drew. `correcting`: a task just ended in a way that invites a retry
/// (actor::correcting).
fn hear(turn: &mut Option<Turn>, id: u64, words: &str, now: Instant, speaking: bool, correcting: bool) -> Option<(Reply, Option<Reaction>)> {
    use crate::tester::said;
    let prev = turn.replace(Turn { id, words: words.to_string(), at: now, reply: None })?;
    let reply = prev.reply?;
    let soon = now.saturating_duration_since(prev.at) < said::CORRECTION;
    let corrected = crate::heard_fixes::is_no(words) || (correcting && said::overlap(&prev.words, words) >= 0.5);
    let r = judge(soon, corrected, speaking, said::is_laughter(words), reply.asked);
    Some((reply, r))
}

/// The sentence last heard, for [`replied`].
pub fn turn() -> u64 {
    TURN.lock().ok().and_then(|t| t.as_ref().map(|t| t.id)).unwrap_or(0)
}

/// Pano replied to sentence `turn` (from [`turn`]) in words; `by` is whose model wrote it. Once
/// another sentence is heard, a late reply to an earlier one isn't learned from.
pub fn replied(turn: u64, text: &str, by: Option<&str>) {
    let front = crate::desktop::front_window();
    let learn = by != Some(crate::actor::RULE) && moment(&front).is_none() && crate::tester::censor::place_of_title(&front).is_none();
    if let Ok(mut t) = TURN.lock() {
        if let Some(t) = t.as_mut().filter(|t| t.id == turn) {
            t.reply = Some(Reply { text: text.to_string(), at_ms: crate::now::millis(), asked: text.trim_end().ends_with('?'), learn });
        }
    }
}

/// The value the account keeps for setting `tone`: the profile, or null while there's none.
pub fn value() -> Value {
    let p = current();
    if p.is_empty() {
        return Value::Null;
    }
    serde_json::to_value(p).unwrap_or(Value::Null)
}

/// The account's value for `tone` (from another computer, or this one earlier): merged into the
/// profile kept here. Null, or a value from before (a tone tag and words), adds nothing.
pub fn apply(v: &Value) {
    let Some(theirs) = profile_of(v) else { return };
    with(|k| {
        let merged = merge(&k.profile, &theirs);
        if merged != k.profile {
            k.profile = merged;
            save(k);
        }
    });
}

fn profile_of(v: &Value) -> Option<Profile> {
    if !v.is_object() || v.get("tag").is_some() {
        return None;
    }
    let mut p: Profile = serde_json::from_value(v.clone()).ok()?;
    p.examples.retain(|e| Reaction::ALL.iter().any(|r| r.tag() == e.reaction));
    for e in p.examples.iter_mut() {
        e.reply = e.reply.replace(['<', '>'], "").chars().take(REPLY_MAX).collect();
    }
    p.examples = select(p.examples);
    Some(p)
}

/// Notes a moment that just happened (a delete for good asked about, a checkout opened).
pub fn note(m: Moment) {
    if let Ok(mut n) = NOTED.lock() {
        *n = Some((m, Instant::now()));
    }
}

/// The moment now, if any: a safety warning up, a money program or site in front, a moment noted
/// in the last two minutes, or a task that ended in an error in the last two minutes.
pub fn moment(front_window: &str) -> Option<Moment> {
    let noted = NOTED.lock().ok().and_then(|n| *n).filter(|(_, at)| at.elapsed() < MOMENT_LASTS).map(|(m, _)| m);
    let now = chrono::Utc::now().timestamp_millis();
    let failed = crate::actor::tasks_between(now - MOMENT_LASTS.as_millis() as i64, now)
        .iter()
        .rev()
        .find(|t| t.outcome.is_some())
        .is_some_and(|t| t.outcome.as_deref() == Some("error"));
    pick(crate::stop_signs::threat_active(), money_in_front(front_window), noted, failed)
}

/// Which moment wins when several apply: safety, then deleted, money, error.
fn pick(threat: bool, money: bool, noted: Option<Moment>, failed: bool) -> Option<Moment> {
    if threat {
        return Some(Moment::Safety);
    }
    if noted == Some(Moment::Deleted) {
        return noted;
    }
    if money {
        return Some(Moment::Money);
    }
    noted.or(failed.then_some(Moment::Error))
}

/// A bank, payment or shop-checkout window in front (the Training Program's own list).
fn money_in_front(front_window: &str) -> bool {
    crate::tester::censor::place_of_title(front_window) == Some(crate::tester::censor::Place::Bank)
}

/// The main model's note: the learned profile and the moment, as bare data, with the instruction
/// line once the open model's is approved. Empty when there's neither.
pub fn request_note(front_window: &str) -> String {
    let moment = moment(front_window).map(Moment::tag);
    if let Ok(mut l) = LAST_MOMENT.lock() {
        *l = Some((moment, Instant::now()));
    }
    note_for(&current(), moment, crate::descriptions::message("tone_line").as_deref(), crate::now::millis())
}

fn note_for(p: &Profile, moment: Option<&str>, line: Option<&str>, now_ms: i64) -> String {
    let mut out = String::new();
    if !p.is_empty() {
        let c = p.total();
        out.push_str(&format!(
            "<tone_profile replies=\"{}\" laughed=\"{}\" cut_off=\"{}\" re_asked=\"{}\" ignored=\"{}\">\n",
            c.replies, c.laughed, c.cut_off, c.re_asked, c.ignored
        ));
        for e in &p.examples {
            let days = (now_ms - e.at).max(0) / 86_400_000;
            out.push_str(&format!("<reply reaction=\"{}\" days_ago=\"{days}\">{}</reply>\n", e.reaction, e.reply.replace(['<', '>'], "")));
        }
        out.push_str("</tone_profile>\n");
    }
    if let Some(m) = moment {
        out.push_str(&format!("<moment>{m}</moment>\n"));
    }
    if let (false, Some(line)) = (out.is_empty(), line) {
        out.push_str(line.trim());
        out.push('\n');
    }
    out
}

/// The moment last given to the main model, within the last two minutes (for the Training
/// Program's record of its reply).
pub fn last_moment() -> Option<&'static str> {
    LAST_MOMENT.lock().ok().and_then(|l| *l).filter(|(_, at)| at.elapsed() < MOMENT_LASTS).and_then(|(m, _)| m)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn kept(device: &str) -> Kept {
        Kept { device: device.into(), ..Kept::default() }
    }

    #[test]
    fn reactions_change_the_profile() {
        let mut k = kept("a");
        learn(&mut k, "Sure, opening it.", 1_000, None);
        learn(&mut k, "Why did the cursor cross the road?", 2_000, Some(Reaction::Laughed));
        learn(&mut k, "Here is a long explanation of every setting in the panel...", 3_000, Some(Reaction::CutOff));
        let c = k.profile.total();
        assert_eq!((c.replies, c.laughed, c.cut_off, c.re_asked, c.ignored), (3, 1, 1, 0, 0));
        assert_eq!(k.profile.examples.len(), 2, "a reply with no reaction is counted, not kept");
        assert_eq!(k.profile.examples[0].reaction, "cut_off", "newest first");
        assert_eq!(k.profile.examples[1].reply, "Why did the cursor cross the road?");
    }

    #[test]
    fn judged_by_code() {
        assert_eq!(judge(true, true, true, true, true), Some(Reaction::ReAsked));
        assert_eq!(judge(true, false, true, true, false), Some(Reaction::CutOff));
        assert_eq!(judge(true, false, false, true, false), Some(Reaction::Laughed));
        assert_eq!(judge(true, false, false, false, true), None, "a question answered in time");
        assert_eq!(judge(false, false, false, false, true), Some(Reaction::Ignored));
        assert_eq!(judge(false, true, true, true, false), None, "too late to react to it");
    }

    #[test]
    fn examples_fit_and_take_turns() {
        let mut k = kept("a");
        let long = "x".repeat(REPLY_MAX);
        for i in 0..40 {
            learn(&mut k, &long, 100 + i, Some(Reaction::CutOff));
        }
        learn(&mut k, "ha, nice", 0, Some(Reaction::Laughed));
        let chars: usize = k.profile.examples.iter().map(|e| e.reply.chars().count()).sum();
        assert!(chars <= EXAMPLES_CHARS);
        assert!(k.profile.examples.iter().any(|e| e.reaction == "laughed"), "the old laugh keeps its turn");
        assert_eq!(k.profile.examples[0].at, 139, "the newest cut-off stays");
        assert_eq!(k.profile.total().cut_off, 40, "every reply is counted");
    }

    #[test]
    fn computers_merge_without_losing_either() {
        let (mut a, mut b) = (kept("a"), kept("b"));
        learn(&mut a, "one", 10, Some(Reaction::Laughed));
        learn(&mut b, "two", 20, Some(Reaction::ReAsked));
        learn(&mut b, "three", 30, None);
        let ab = merge(&a.profile, &b.profile);
        let ba = merge(&b.profile, &a.profile);
        assert_eq!(ab, ba, "the same either way round");
        assert_eq!(ab.total().replies, 3);
        assert_eq!(ab.examples.len(), 2);
        assert_eq!(merge(&ab, &a.profile), ab, "merging again changes nothing");
        // An older copy of a computer's counts doesn't lower them.
        learn(&mut a, "four", 40, None);
        assert_eq!(merge(&a.profile, &ab).counts["a"].replies, 2);
    }

    #[test]
    fn account_value_round_trips_and_old_values_drop() {
        let mut k = kept("a");
        learn(&mut k, "Done <now>", 5, Some(Reaction::Laughed));
        let v = serde_json::to_value(&k.profile).unwrap();
        assert_eq!(profile_of(&v), Some(k.profile.clone()));
        assert_eq!(profile_of(&serde_json::json!({ "tag": "playful", "words": "be funnier" })), None);
        assert_eq!(profile_of(&Value::Null), None);
        let odd = serde_json::json!({ "examples": [{ "id": "z-1", "at": 1, "reaction": "funny", "reply": "hi" }] });
        assert!(profile_of(&odd).unwrap().examples.is_empty(), "only reactions code decides are kept");
    }

    /// A conversation, sentence by sentence with its timing, through the same steps Panoram takes
    /// when it hears a sentence and replies: the profile it leaves, and the note the main model
    /// gets next (`cargo test tone::tests::a_conversation -- --nocapture` prints it).
    #[test]
    fn a_conversation_teaches_the_profile() {
        let start = Instant::now();
        let mut k = kept("pc1");
        let mut turn = None;
        // (seconds in, what the person said, Pano still speaking, Pano's reply to it)
        let said: &[(u64, &str, bool, Option<&str>)] = &[
            (0, "what's on my calendar today", false, Some("You have three things today. First, at nine, a stand-up with the design team, which usually runs about fifteen minutes and covers yesterday's work, today's plans and anything blocking. Then at noon...")),
            (6, "just the times", true, Some("9, 12 and 4.")),
            (14, "thanks", false, Some("Any time. Want me to set reminders?")),
            (60, "open spotify", false, Some("Opening Spotify. Prepare for bangers.")),
            (63, "haha", false, None),
            (120, "remind me to call mom", false, Some("When should I remind you?")),
            (125, "no I said call mom", false, Some("Got it, a reminder to call Mom. When?")),
            (130, "at six", false, Some("Done: six o'clock, call Mom.")),
            (400, "what time is it", false, None),
        ];
        for (i, (at, words, speaking, reply)) in said.iter().enumerate() {
            let now = start + Duration::from_secs(*at);
            if let Some((r, reaction)) = hear(&mut turn, i as u64 + 1, words, now, *speaking, false) {
                learn(&mut k, &r.text, r.at_ms, reaction);
            }
            if let (Some(t), Some(text)) = (turn.as_mut(), reply) {
                t.reply = Some(Reply { text: text.to_string(), at_ms: *at as i64 * 1000, asked: text.ends_with('?'), learn: true });
            }
        }
        let c = k.profile.total();
        assert_eq!((c.replies, c.laughed, c.cut_off, c.re_asked, c.ignored), (7, 1, 1, 1, 1));
        let kept: Vec<(&str, &str)> = k.profile.examples.iter().map(|e| (e.reaction.as_str(), e.reply.as_str())).collect();
        assert_eq!(kept[0], ("re_asked", "When should I remind you?"), "newest first");
        assert!(kept.contains(&("laughed", "Opening Spotify. Prepare for bangers.")));
        assert!(kept.contains(&("ignored", "Any time. Want me to set reminders?")));
        assert!(kept.iter().any(|(r, t)| *r == "cut_off" && t.starts_with("You have three things today.")));
        println!("{}", note_for(&k.profile, None, None, 400_000));
    }

    #[test]
    fn moments_rank() {
        assert_eq!(pick(true, true, Some(Moment::Deleted), true), Some(Moment::Safety));
        assert_eq!(pick(false, true, Some(Moment::Deleted), true), Some(Moment::Deleted));
        assert_eq!(pick(false, true, None, true), Some(Moment::Money));
        assert_eq!(pick(false, false, None, true), Some(Moment::Error));
        assert_eq!(pick(false, false, None, false), None);
    }

    #[test]
    fn note_is_bare_data() {
        let mut k = kept("a");
        learn(&mut k, "Want the <short> version?", 0, Some(Reaction::Ignored));
        let note = note_for(&k.profile, Some("error"), None, 2 * 86_400_000);
        assert_eq!(
            note,
            "<tone_profile replies=\"1\" laughed=\"0\" cut_off=\"0\" re_asked=\"0\" ignored=\"1\">\n\
             <reply reaction=\"ignored\" days_ago=\"2\">Want the short version?</reply>\n\
             </tone_profile>\n<moment>error</moment>\n"
        );
        assert_eq!(note_for(&Profile::default(), None, Some("line"), 0), "");
        assert!(note_for(&Profile::default(), Some("money"), Some("line"), 0).ends_with("line\n"));
    }
}

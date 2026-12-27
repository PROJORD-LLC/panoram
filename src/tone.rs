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
//! - **Where it's kept** (owner, Dec 26, 2026: one copy, in the Projord account): the account
//!   keeps the one profile, sealed, as setting `tone` (projord-accounts worker/settings.js,
//!   shared/tone-profile.js), and every computer signed in reads it. Each computer sends what it
//!   learned ([`send`], with the regular settings check in account_settings.rs, never on its own
//!   timer): its replies with their reactions since the last send, and its own counts so far
//!   (`POST /api/settings/tone/learned`), and the account chooses which replies stay by the same
//!   rule as [`select`]. `tone.json` keeps a read-only copy of the account's profile for offline
//!   use, and what this computer learned that the account hasn't taken yet; once taken, it leaves
//!   the queue. What the main model sees ([`current`]) is the copy with the queue added.
//! - **Clearing** ([`forget_all`], "Delete my data"): the copy and the queue go here at once,
//!   and the account's profile is deleted at the next check (`DELETE /api/settings/tone`), which
//!   notes when (`cleared_at`). Every other computer sends the `cleared_at` it last read with
//!   what it learned; the account refuses a batch from before a clear, and a computer that reads
//!   a newer clear drops its copy, its queue and its counts, so nothing learned before the
//!   delete comes back. Deleting the account deletes the profile with it; another account
//!   signing in here starts from nothing.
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

/// The learned profile: what the account keeps as setting `tone` (projord-accounts
/// shared/tone-profile.js, the same shape).
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Profile {
    /// Computer key → its counts.
    #[serde(default)]
    pub counts: BTreeMap<String, Counts>,
    /// Newest first.
    #[serde(default)]
    pub examples: Vec<Example>,
    /// When "Delete my data" last emptied it, in milliseconds since 1970 (0: never).
    #[serde(default)]
    pub cleared_at: i64,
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

/// What `tone.json` holds. A file from before the account kept the one copy (a merged
/// `profile`) reads as nothing kept but the computer's key.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
struct Kept {
    /// This computer's random key (not linked to anything else).
    #[serde(default)]
    device: String,
    /// The last number given to a reply here.
    #[serde(default)]
    seq: u64,
    /// The Projord account the rest belongs to ("" before the first sign-in).
    #[serde(default)]
    account: String,
    /// The account's profile as last read: a read-only copy for offline use.
    #[serde(default)]
    cache: Profile,
    /// The account's `cleared_at` last read (None: not read from this account yet).
    #[serde(default)]
    known_clear: Option<i64>,
    /// Replies learned here that the account hasn't taken yet, chosen by [`select`].
    #[serde(default)]
    queue: Vec<Example>,
    /// This computer's counts since the last clear it read.
    #[serde(default)]
    counts: Counts,
    /// The counts the account last took.
    #[serde(default)]
    counts_sent: Counts,
    /// "Delete my data" was said: the account's profile is deleted at the next check.
    #[serde(default)]
    delete_pending: bool,
}

/// What one computer sends: its replies not yet taken and its counts, after the clear it last
/// read (projord-accounts shared/tone-profile.js `readLearned`).
#[derive(Clone, Debug, PartialEq, Serialize)]
struct Batch {
    since: i64,
    computer: String,
    counts: Counts,
    examples: Vec<Example>,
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

/// The profile the main model sees: the account's, with what this computer learned that the
/// account hasn't taken yet.
pub fn current() -> Profile {
    with(|k| view(k))
}

fn view(k: &Kept) -> Profile {
    let mut counts = k.cache.counts.clone();
    if k.counts != Counts::default() {
        counts.entry(k.device.clone()).or_default().max(&k.counts);
    }
    Profile { counts, examples: select(k.cache.examples.iter().chain(&k.queue).cloned().collect()), cleared_at: k.cache.cleared_at }
}

/// The examples to keep: newest first, taking turns between the reactions, while their text fits
/// in [`EXAMPLES_CHARS`] (and at most [`EXAMPLES_MAX`] of them). Always in the same order for
/// the same examples. The account chooses by the same rule (projord-accounts
/// shared/tone-profile.js `selectExamples`).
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

/// Adds one reply and the reaction it drew (None: no reaction) to what this computer will send.
fn learn(k: &mut Kept, text: &str, at_ms: i64, reaction: Option<Reaction>) {
    k.counts.replies += 1;
    let Some(r) = reaction else { return };
    *k.counts.of(r) += 1;
    let reply: String = text.trim().replace(['<', '>'], "").chars().take(REPLY_MAX).collect();
    if reply.is_empty() {
        return;
    }
    k.seq += 1;
    let mut all = std::mem::take(&mut k.queue);
    all.push(Example { id: format!("{}-{}", k.device, k.seq), at: at_ms, reaction: r.tag().into(), reply });
    k.queue = select(all);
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

/// The account `account` signs in here: what was kept for another account goes (what was learned
/// before any sign-in stays, to be sent to this one).
fn begin(k: &mut Kept, account: &str) {
    if k.account == account {
        return;
    }
    if !k.account.is_empty() {
        k.queue.clear();
        k.counts = Counts::default();
    }
    k.account = account.to_string();
    k.cache = Profile::default();
    k.known_clear = None;
    k.counts_sent = Counts::default();
    k.delete_pending = false;
}

/// What to send now: nothing until the account's profile has been read once (so a clear made
/// elsewhere is known first), or when nothing is new.
fn outgoing(k: &Kept) -> Option<Batch> {
    let since = k.known_clear?;
    if k.delete_pending || (k.queue.is_empty() && k.counts == k.counts_sent) {
        return None;
    }
    Some(Batch { since, computer: k.device.clone(), counts: k.counts.clone(), examples: k.queue.clone() })
}

/// The account took `b`: its replies leave the queue (those learned since stay).
fn taken(k: &mut Kept, b: &Batch) {
    k.queue.retain(|e| !b.examples.iter().any(|s| s.id == e.id));
    k.counts_sent = b.counts.clone();
}

/// The account's profile, read: it becomes the copy here. When it was cleared since the clear
/// last read, everything this computer held from before goes, never to be sent.
fn read_account(k: &mut Kept, v: &Value) {
    if k.delete_pending {
        return;
    }
    let p = profile_of(v).unwrap_or_default();
    if p.cleared_at > k.known_clear.unwrap_or(0) {
        k.queue.clear();
        k.counts = Counts::default();
        k.counts_sent = Counts::default();
    }
    k.known_clear = Some(p.cleared_at);
    k.cache = p;
}

/// The account deleted its profile at this computer's request (`v`: what it keeps now).
fn cleared(k: &mut Kept, v: &Value) {
    k.cache = profile_of(v).unwrap_or_default();
    k.known_clear = Some(k.cache.cleared_at);
    k.delete_pending = false;
}

/// One call to the account's settings API (account_settings.rs `call`).
pub type Call<'a> = &'a dyn Fn(crate::account::Method, &str, Option<Value>) -> anyhow::Result<Option<Value>>;

/// Keeps the profile in step with the account `account` signed in here, with the regular
/// settings check (account_settings.rs): first the delete asked for here, then what this
/// computer learned. The account's profile itself comes with the check's read ([`from_account`]).
pub fn send(account: &str, call: Call) -> anyhow::Result<()> {
    use crate::account::Method;
    let delete = with(|k| {
        begin(k, account);
        save(k);
        k.delete_pending
    });
    if delete {
        let Some(answer) = call(Method::Delete, "/api/settings/tone", None)? else { return Ok(()) };
        with(|k| {
            if k.account == account {
                cleared(k, &answer["setting"]);
                save(k);
            }
        });
    }
    let Some(batch) = with(|k| outgoing(k)) else { return Ok(()) };
    let Some(answer) = call(Method::Post, "/api/settings/tone/learned", Some(serde_json::to_value(&batch)?))? else { return Ok(()) };
    with(|k| {
        if k.account != account {
            return;
        }
        if answer["taken"] == Value::Bool(true) {
            taken(k, &batch);
        }
        read_account(k, &answer["setting"]);
        save(k);
    });
    Ok(())
}

/// The account's value for `tone` from the regular settings read (null: none yet).
pub fn from_account(account: &str, v: &Value) {
    with(|k| {
        if k.account == account {
            read_account(k, v);
            save(k);
        }
    });
}

/// "Delete my data": the profile goes from this computer now, and from the account at the next
/// check (sent soon), and from every other computer when it next reads the account.
pub fn forget_all() {
    if let Ok(mut t) = TURN.lock() {
        *t = None;
    }
    with(|k| {
        forget(k);
        save(k);
    });
    crate::account_settings::sync_soon();
}

fn forget(k: &mut Kept) {
    k.queue.clear();
    k.counts = Counts::default();
    k.counts_sent = Counts::default();
    k.cache = Profile::default();
    k.delete_pending = true;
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
        let c = view(&k).total();
        assert_eq!((c.replies, c.laughed, c.cut_off, c.re_asked, c.ignored), (3, 1, 1, 0, 0));
        assert_eq!(view(&k).examples.len(), 2, "a reply with no reaction is counted, not kept");
        assert_eq!(view(&k).examples[0].reaction, "cut_off", "newest first");
        assert_eq!(view(&k).examples[1].reply, "Why did the cursor cross the road?");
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
        let chars: usize = view(&k).examples.iter().map(|e| e.reply.chars().count()).sum();
        assert!(chars <= EXAMPLES_CHARS);
        assert!(view(&k).examples.iter().any(|e| e.reaction == "laughed"), "the old laugh keeps its turn");
        assert_eq!(view(&k).examples[0].at, 139, "the newest cut-off stays");
        assert_eq!(view(&k).total().cut_off, 40, "every reply is counted");
    }

    /// The account's side of a batch (projord-accounts shared/tone-profile.js `applyLearned`).
    fn account_takes(p: &mut Profile, b: &Batch) -> bool {
        if p.cleared_at > b.since {
            return false;
        }
        p.counts.entry(b.computer.clone()).or_default().max(&b.counts);
        p.examples = select(p.examples.iter().chain(&b.examples).cloned().collect());
        true
    }

    /// One regular check on computer `k` against the account `acc`: the delete asked for, the
    /// batch, then the read.
    fn check(k: &mut Kept, acc: &mut Profile, now: i64) {
        begin(k, "acct");
        if k.delete_pending {
            *acc = Profile { cleared_at: now.max(acc.cleared_at + 1), ..Profile::default() };
            cleared(k, &serde_json::to_value(&*acc).unwrap());
        }
        if let Some(b) = outgoing(k) {
            if account_takes(acc, &b) {
                taken(k, &b);
            }
        }
        read_account(k, &serde_json::to_value(&*acc).unwrap());
    }

    #[test]
    fn two_computers_sending_lose_nothing() {
        let (mut a, mut b, mut acc) = (kept("a"), kept("b"), Profile::default());
        check(&mut a, &mut acc, 0);
        check(&mut b, &mut acc, 0);
        learn(&mut a, "one", 10, Some(Reaction::Laughed));
        learn(&mut b, "two", 20, Some(Reaction::ReAsked));
        learn(&mut b, "three", 30, None);
        // Both build their batch before either reaches the account.
        let (ba, bb) = (outgoing(&a).unwrap(), outgoing(&b).unwrap());
        assert!(account_takes(&mut acc, &bb) && account_takes(&mut acc, &ba));
        assert!(account_takes(&mut acc, &ba), "sent twice (the answer was lost)");
        taken(&mut a, &ba);
        taken(&mut b, &bb);
        read_account(&mut a, &serde_json::to_value(&acc).unwrap());
        read_account(&mut b, &serde_json::to_value(&acc).unwrap());
        assert_eq!(acc.total().replies, 3, "each computer counted once");
        assert_eq!(acc.examples.len(), 2);
        assert_eq!(view(&a), view(&b), "every computer follows the one copy");
        assert!(a.queue.is_empty() && outgoing(&a).is_none(), "taken: nothing left to send");
    }

    #[test]
    fn offline_reactions_arrive_later() {
        let (mut a, mut acc) = (kept("a"), Profile::default());
        check(&mut a, &mut acc, 0);
        // Offline: learned and used here, waiting to be sent.
        learn(&mut a, "offline joke", 50, Some(Reaction::Laughed));
        assert_eq!(view(&a).examples.len(), 1, "used here before the account has it");
        assert!(acc.examples.is_empty());
        // Back online, the next check sends it, and it leaves the queue.
        let b = outgoing(&a).unwrap();
        learn(&mut a, "said meanwhile", 60, Some(Reaction::CutOff));
        assert!(account_takes(&mut acc, &b));
        taken(&mut a, &b);
        assert_eq!(a.queue.len(), 1, "what was learned during the send waits for the next");
        check(&mut a, &mut acc, 0);
        assert!(a.queue.is_empty());
        assert_eq!(acc.examples.len(), 2);
        // Nothing is sent before this account's profile was read once.
        let mut fresh = kept("c");
        learn(&mut fresh, "hi", 1, Some(Reaction::Laughed));
        assert!(outgoing(&fresh).is_none());
    }

    #[test]
    fn deleted_data_never_comes_back() {
        let (mut a, mut b, mut acc) = (kept("a"), kept("b"), Profile::default());
        check(&mut a, &mut acc, 0);
        check(&mut b, &mut acc, 0);
        learn(&mut a, "a before", 10, Some(Reaction::Laughed));
        learn(&mut b, "b sent before", 11, Some(Reaction::Laughed));
        check(&mut a, &mut acc, 12);
        check(&mut b, &mut acc, 12);
        // b learns more before it hears of the delete.
        learn(&mut b, "b learned before the delete", 20, Some(Reaction::CutOff));
        // "Delete my data" on a: gone here at once, from the account at its next check.
        forget(&mut a);
        assert_eq!(view(&a), Profile::default());
        learn(&mut a, "a after", 40, Some(Reaction::Ignored));
        check(&mut a, &mut acc, 30);
        assert!(acc.cleared_at == 30 && acc.examples.iter().all(|e| e.reply == "a after"), "only what came after: {acc:?}");
        // b's next check: its batch is refused, and it drops its copy, queue and counts.
        check(&mut b, &mut acc, 50);
        assert!(acc.examples.iter().all(|e| !e.reply.starts_with("b ")));
        assert!(view(&b).examples.iter().all(|e| !e.reply.starts_with("b ")), "b's copy follows");
        assert_eq!(b.counts, Counts::default());
        assert!(outgoing(&b).is_none(), "nothing from before is ever sent");
        assert_eq!(acc.counts.get("b"), None);
        // What b learns from now on is sent.
        learn(&mut b, "b after", 60, Some(Reaction::Laughed));
        check(&mut b, &mut acc, 61);
        assert!(acc.examples.iter().any(|e| e.reply == "b after"));
    }

    #[test]
    fn another_account_starts_from_nothing() {
        let mut k = kept("a");
        learn(&mut k, "before signing in", 1, Some(Reaction::Laughed));
        begin(&mut k, "first");
        assert_eq!(k.queue.len(), 1, "learned before any sign-in goes to the first account");
        read_account(&mut k, &Value::Null);
        begin(&mut k, "second");
        assert!(k.queue.is_empty() && k.known_clear.is_none() && view(&k) == Profile::default());
    }

    #[test]
    fn account_value_round_trips_and_old_values_drop() {
        let mut k = kept("a");
        learn(&mut k, "Done <now>", 5, Some(Reaction::Laughed));
        let v = serde_json::to_value(&view(&k)).unwrap();
        assert_eq!(profile_of(&v), Some(view(&k)));
        assert_eq!(profile_of(&serde_json::json!({ "tag": "playful", "words": "be funnier" })), None);
        assert_eq!(profile_of(&Value::Null), None);
        // A profile merged by computers before the account kept the one copy: never cleared.
        let merged = serde_json::json!({ "counts": { "b": { "replies": 2 } }, "examples": [{ "id": "b-1", "at": 1, "reaction": "laughed", "reply": "hi" }] });
        assert_eq!(profile_of(&merged).unwrap().cleared_at, 0);
        // tone.json from before: only the computer's key stays.
        let old: Kept = serde_json::from_value(serde_json::json!({ "device": "abc", "seq": 4, "profile": merged })).unwrap();
        assert_eq!((old.device.as_str(), old.seq, view(&old)), ("abc", 4, Profile::default()));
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
        let c = view(&k).total();
        assert_eq!((c.replies, c.laughed, c.cut_off, c.re_asked, c.ignored), (7, 1, 1, 1, 1));
        let p = view(&k);
        let kept: Vec<(&str, &str)> = p.examples.iter().map(|e| (e.reaction.as_str(), e.reply.as_str())).collect();
        assert_eq!(kept[0], ("re_asked", "When should I remind you?"), "newest first");
        assert!(kept.contains(&("laughed", "Opening Spotify. Prepare for bangers.")));
        assert!(kept.contains(&("ignored", "Any time. Want me to set reminders?")));
        assert!(kept.iter().any(|(r, t)| *r == "cut_off" && t.starts_with("You have three things today.")));
        println!("{}", note_for(&view(&k), None, None, 400_000));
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
        let note = note_for(&view(&k), Some("error"), None, 2 * 86_400_000);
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

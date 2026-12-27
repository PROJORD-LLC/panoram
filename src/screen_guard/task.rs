//! The running task's state: questions up, answers heard, declined actions and permits held.

use super::*;

/// What became of something the user said while a question might be up.
#[derive(Debug, PartialEq, Eq)]
pub enum Heard {
    /// It answered the question (yes, or a short no): nothing else to do with it.
    Answered,
    /// Not an answer, or no question was up: handle it as usual. If a question was up, it's
    /// cancelled.
    Passed,
}

pub(super) struct Ask {
    pub(super) id: u64,
    pub(super) question: String,
    pub(super) answer: Option<bool>,
}

pub(super) static ASK: Mutex<Option<Ask>> = Mutex::new(None);
/// Tests that put up a question take turns.
#[cfg(test)]
pub static TEST_QUESTIONS: Mutex<()> = Mutex::new(());
/// For tests elsewhere: the question that's up and not yet answered.
#[cfg(test)]
pub fn question_up() -> Option<String> {
    ASK.lock().ok().and_then(|a| a.as_ref().filter(|a| a.answer.is_none()).map(|a| a.question.clone()))
}
pub(super) static ANSWERED: Condvar = Condvar::new();
pub(super) static NEXT: AtomicU64 = AtomicU64::new(1);

/// Something the user said (engine.rs, from the microphone). `sure`: Whisper was sure it was
/// words, and it didn't start while Pano was talking, so it's the user's own voice. Only this
/// can let a held action go.
pub fn hear(text: &str, sure: bool) -> Heard {
    let mut ask = ASK.lock().unwrap_or_else(|e| e.into_inner());
    let Some(a) = ask.as_mut().filter(|a| a.answer.is_none()) else { return Heard::Passed };
    // Pano's own question heard back through the speakers.
    if words_of(text) == words_of(&a.question) {
        return Heard::Passed;
    }
    let said = answer(text);
    let short = words_of(text).len() <= 4;
    let (result, heard) = match said {
        Some(true) if sure => (Some(true), Heard::Answered),
        // Maybe the user, maybe Pano's voice: neither a yes nor a no. The question stays up.
        Some(true) => (None, Heard::Answered),
        Some(false) if short && !crate::router::is_stop_phrase(text) => (Some(false), Heard::Answered),
        // A no with more in it ("no, the blue one"), "stop", or something else: the action is
        // cancelled and what was said is handled as usual.
        _ => (Some(false), Heard::Passed),
    };
    if result.is_some() {
        a.answer = result;
        ANSWERED.notify_all();
    }
    heard
}

// ───────────────────────────── The task's state ─────────────────────────────

/// A no, remembered for the rest of the task.
#[derive(Clone, Debug)]
pub(super) struct Declined {
    pub(super) window: String,
    pub(super) what: What,
    pub(super) point: Option<(i32, i32)>,
    pub(super) rect: Option<[i32; 4]>,
}

impl Declined {
    /// Whether a new held action is the one the user said no to, tried again.
    pub(super) fn covers(&self, window: &str, what: What, point: Option<(i32, i32)>, rect: Option<[i32; 4]>) -> bool {
        if window != self.window {
            return false;
        }
        let inside = |r: [i32; 4], p: (i32, i32)| p.0 >= r[0] - 8 && p.0 <= r[2] + 8 && p.1 >= r[1] - 8 && p.1 <= r[3] + 8;
        let near = match (self.point, point) {
            (Some(a), Some(b)) => (a.0 - b.0).abs() <= 40 && (a.1 - b.1).abs() <= 40,
            _ => false,
        };
        let same_target = near
            || matches!((self.rect, point), (Some(r), Some(p)) if inside(r, p))
            || matches!((rect, self.point), (Some(r), Some(p)) if inside(r, p))
            || (rect.is_some() && rect == self.rect);
        same_target || what == self.what
    }
}

pub(super) struct Task {
    pub(super) ui: UiHandle,
    pub(super) speak: crate::voice::Speak,
    pub(super) cancel: Arc<AtomicBool>,
    pub(super) described: String,
    pub(super) declined: Vec<Declined>,
    /// A mouse down the user allowed: the mouse up that finishes it isn't asked about again.
    pub(super) allowed_down: Option<(i32, i32)>,
    /// The user's own words for this task asked to minimize, maximize or resize a window.
    pub(super) sized_ok: bool,
    /// The user's own words asked to close one tab ("close this tab", "close the YouTube tab"),
    /// with the words that name it: a close Panoram is confident is that one goes ahead without
    /// asking ([`tab_confident`]). Used up by the first.
    pub(super) tab_ask: Option<Vec<String>>,
    /// The user's own words for this task (stop_signs.rs: which site they asked to sign in to).
    pub(super) words: String,
    /// What the user said yes to and the AI hasn't pressed yet.
    pub(super) permits: Vec<Permit>,
    /// The sign-in the user said Pano may click through, if one is under way ([`SignInPass`]).
    pub(super) sign_in: Option<SignInPass>,
    /// The AI's turns in this task so far ([`next_turn`]).
    pub(super) turn: u64,
    /// A repeat (agent.rs `run_repeat`) is running: no permit is used, so a repeated risky press
    /// always needs a new request.
    pub(super) repeating: bool,
    /// What changed since the user's yes to a kind ([`sight::differs`], or another window): the
    /// next question for that kind says it.
    pub(super) changed: Option<(What, String)>,
    /// Text read from files in this task (door.rs `open_page`).
    pub(super) reads: Vec<String>,
}

/// Each lane's task (plan AA, lanes.rs): its noes, its unused yeses and who to ask through. A
/// permit lives in the lane the user said yes to, so one lane's yes can't be spent by another.
pub(super) static TASK: PerLane = PerLane(Mutex::new(Vec::new()));

/// The tasks of the running lanes, each under its lane's id. Locked like a `Mutex<Option<Task>>`:
/// the guard reads and writes the task of the lane this thread works for ([`crate::lanes::here`]).
/// A thread with no lane (the input hook, tests) gets the lane holding the keyboard and mouse,
/// else the newest task.
pub(super) struct PerLane(Mutex<Vec<(u64, Option<Task>)>>);

pub(super) struct LaneTask<'a> {
    all: std::sync::MutexGuard<'a, Vec<(u64, Option<Task>)>>,
    at: usize,
}

impl std::ops::Deref for LaneTask<'_> {
    type Target = Option<Task>;
    fn deref(&self) -> &Option<Task> {
        &self.all[self.at].1
    }
}

impl std::ops::DerefMut for LaneTask<'_> {
    fn deref_mut(&mut self) -> &mut Option<Task> {
        &mut self.all[self.at].1
    }
}

impl PerLane {
    /// This thread's lane's task. Never poisoned: a panic elsewhere leaves the list as it was.
    pub(super) fn lock(&self) -> std::sync::LockResult<LaneTask<'_>> {
        let mut all = self.0.lock().unwrap_or_else(|e| e.into_inner());
        let key = crate::lanes::here().unwrap_or_else(|| {
            let hands = crate::lanes::holder(&crate::lanes::Thing::Keyboard).filter(|h| all.iter().any(|(k, t)| k == h && t.is_some()));
            hands.or_else(|| all.iter().rev().find(|(_, t)| t.is_some()).map(|(k, _)| *k)).unwrap_or(0)
        });
        all.retain(|(k, t)| t.is_some() || *k == key);
        let at = match all.iter().position(|(k, _)| *k == key) {
            Some(i) => i,
            None => {
                all.push((key, None));
                all.len() - 1
            }
        };
        Ok(LaneTask { all, at })
    }
}

/// A new task (agent.rs): Pano asks through this task's voice and window, and earlier noes and
/// unused yeses are forgotten, since the user has just asked for something new.
pub fn begin(ui: &UiHandle, speak: &crate::voice::Speak, cancel: &Arc<AtomicBool>) {
    if let Ok(mut t) = TASK.lock() {
        *t = Some(Task {
            ui: ui.clone(),
            speak: speak.clone(),
            cancel: cancel.clone(),
            described: String::new(),
            declined: vec![],
            allowed_down: None,
            sized_ok: false,
            tab_ask: None,
            words: String::new(),
            permits: vec![],
            sign_in: None,
            turn: 0,
            repeating: false,
            changed: None,
            reads: vec![],
        });
    }
    crate::stop_signs::begin();
}

/// A repeat starts (agent.rs `run_repeat`): from now on no permit is used, since no one asks.
pub fn set_repeating() {
    if let Ok(mut t) = TASK.lock() {
        if let Some(t) = t.as_mut() {
            t.repeating = true;
            t.permits.clear();
            t.sign_in = None;
        }
    }
}

/// The AI starts a new turn of steps (agent.rs, before each batch). A permit lasts through the
/// turn it was granted in and the next one ([`Permit::turn`]).
pub fn next_turn() {
    if let Ok(mut t) = TASK.lock() {
        if let Some(t) = t.as_mut() {
            t.turn += 1;
            let now = t.turn;
            t.permits.retain(|p| p.live(now));
        }
    }
}

/// The task with this `cancel` ended. Until the next one starts, a held action is refused,
/// since there's no one to ask. A task that ends after a newer one began leaves the newer one's
/// alone.
pub fn end(cancel: &Arc<AtomicBool>) {
    if let Ok(mut t) = TASK.lock() {
        if t.as_ref().is_some_and(|t| Arc::ptr_eq(&t.cancel, cancel)) {
            *t = None;
            crate::stop_signs::end();
        }
    }
    // A Skip button left alone during the task can be pressed now.
    crate::skip_ads::recheck();
}

/// Whether Pano is doing a task on the computer now.
pub fn acting() -> bool {
    TASK.lock().is_ok_and(|t| t.is_some())
}

/// Clears the task whichever it is (tests).
#[cfg(test)]
pub(super) fn end_any() {
    if let Ok(mut t) = TASK.lock() {
        *t = None;
    }
}

/// What the user said for this task (agent.rs: their own words from the microphone, never the
/// AI's rewrite). Only these can allow minimizing or maximizing a window without asking.
pub fn set_user_words(text: &str) {
    if let Ok(mut t) = TASK.lock() {
        if let Some(t) = t.as_mut() {
            t.sized_ok = asks_to_size(text);
            t.tab_ask = asks_to_close_tab(text);
            t.words = text.chars().take(2000).collect();
        }
    }
}

/// What the AI said alongside the steps it's about to take (agent.rs). It can only add reasons
/// to ask, never remove one.
pub fn set_described(text: &str) {
    if let Ok(mut t) = TASK.lock() {
        if let Some(t) = t.as_mut() {
            t.described = text.chars().take(2000).collect();
        }
    }
}

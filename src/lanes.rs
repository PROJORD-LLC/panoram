//! Tasks side by side (plan AA): each running task is a lane, with its own thread, its own cancel
//! switch, the request it was given and its last step. There is no cap on how many run: what
//! keeps them apart is what each one claims.
//!
//! - **Claims.** Things only one lane can use at a time: the keyboard, mouse, window in front and
//!   clipboard (claimed together as [`HANDS`]), one program or document ([`Thing::Program`]) and
//!   the speakers for media ([`Thing::Speakers`]). A lane claims a thing the first time it uses it
//!   and holds it until it ends or lets go. A claim another lane holds is refused with a plain
//!   reason ([`Busy`]); the speakers are taken over instead, as a new "play" replaced the old one.
//! - **Waits are events.** [`wait_for`] sleeps until the lane waited on ends or lets go of what it
//!   holds, or the waiting lane is stopped: each of those notifies [`CHANGED`]. No timer.
//! - **Where am I.** A lane's thread knows its lane ([`enter`]); code deep in a task (hands.rs,
//!   the door) asks [`here`]. A thread with no lane (tests, the self-test) claims nothing.
//!
//! Searches, answers, connectors that only read, timers and looking at the screen claim nothing.

use std::cell::Cell;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::time::Instant;

/// Something only one lane can use at a time.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum Thing {
    Keyboard,
    Mouse,
    /// The window in front: input goes there, and focusing another one moves it.
    FrontWindow,
    /// Claimed with the keyboard: a paste uses both.
    Clipboard,
    /// One program or document driven through its own commands (a workbook, a connected app),
    /// by the name the reason says ("Excel's Budget.xlsx").
    Program(String),
    /// Media playing through the speakers (music, a clip). Pano's own voice isn't claimed: its
    /// lines queue (voice.rs).
    Speakers,
}

/// The keyboard, mouse, window in front and clipboard: what a click, a key or typing uses.
pub const HANDS: &[Thing] = &[Thing::Keyboard, Thing::Mouse, Thing::FrontWindow, Thing::Clipboard];

/// One running lane.
struct Lane {
    id: u64,
    request: String,
    cancel: Arc<AtomicBool>,
    /// Its line in the bubble: what it's doing now.
    line: String,
    /// Words the main model handed it (`task_tell`), read at its next step.
    told: Vec<String>,
    started: Instant,
    /// What its line's icon shows (icons.rs key): the service, site or program it works with.
    icon: Option<String>,
}

#[derive(Default)]
struct State {
    lanes: Vec<Lane>,
    /// What's held, and by which lane.
    held: Vec<(Thing, u64)>,
}

static STATE: Mutex<State> = Mutex::new(State { lanes: Vec::new(), held: Vec::new() });
/// Notified when a lane ends, lets go of something, or is stopped.
static CHANGED: Condvar = Condvar::new();
static NEXT: AtomicU64 = AtomicU64::new(1);

thread_local! {
    /// The lane this thread works for (0: none).
    static HERE: Cell<u64> = const { Cell::new(0) };
}

fn state() -> MutexGuard<'static, State> {
    STATE.lock().unwrap_or_else(|e| e.into_inner())
}

/// A lane as the main model and the bubble see it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Running {
    pub id: u64,
    pub request: String,
    pub holds: Vec<Thing>,
    pub line: String,
    pub seconds: u64,
    /// Its line's icon (icons.rs key, see [`icon_of`]).
    pub icon: String,
}

/// A new lane for `request`, stopped by `cancel`. Its thread calls [`enter`] with the id.
pub fn open(request: &str, cancel: Arc<AtomicBool>) -> u64 {
    let id = NEXT.fetch_add(1, Ordering::Relaxed);
    state().lanes.push(Lane { id, request: request.trim().chars().take(300).collect(), cancel, line: String::new(), told: vec![], started: Instant::now(), icon: None });
    id
}

/// The id the next lane will get: every lane opened so far has a lower one (voice.rs: words over
/// Pano close every turn opened before them).
pub fn next_id() -> u64 {
    NEXT.load(Ordering::Relaxed)
}

/// Held by a lane's thread while it runs: the lane ends when it's dropped, freeing all it holds.
pub struct Entered(u64);

/// This thread works for lane `id` until the guard is dropped.
pub fn enter(id: u64) -> Entered {
    HERE.with(|h| h.set(id));
    Entered(id)
}

impl Drop for Entered {
    fn drop(&mut self) {
        HERE.with(|h| h.set(0));
        close(self.0);
    }
}

/// Lane `id` ended: it's taken off the list and everything it held is free.
pub fn close(id: u64) {
    {
        let mut s = state();
        s.lanes.retain(|l| l.id != id);
        s.held.retain(|(_, l)| *l != id);
    }
    wake();
}

/// The lane this thread works for, if any.
pub fn here() -> Option<u64> {
    Some(HERE.with(|h| h.get())).filter(|i| *i != 0)
}

/// Runs `f` as lane `id` on this thread, without ending the lane: work a lane hands to helper
/// threads (copies.rs, saved.rs), and tests.
pub fn as_lane<T>(id: Option<u64>, f: impl FnOnce() -> T) -> T {
    let before = HERE.with(|h| h.replace(id.unwrap_or(0)));
    let out = f();
    HERE.with(|h| h.set(before));
    out
}

/// Whether this thread's lane was stopped. False on a thread with no lane.
pub fn stopped_here() -> bool {
    here().and_then(cancel_of).is_some_and(|c| c.load(Ordering::Relaxed))
}

/// The running lanes, oldest first.
pub fn running() -> Vec<Running> {
    let s = state();
    s.lanes
        .iter()
        .map(|l| Running {
            id: l.id,
            request: l.request.clone(),
            holds: s.held.iter().filter(|(_, by)| *by == l.id).map(|(t, _)| t.clone()).collect(),
            line: l.line.clone(),
            seconds: l.started.elapsed().as_secs(),
            icon: icon_of(l),
        })
        .collect()
}

/// How many lanes are running.
pub fn count() -> usize {
    state().lanes.len()
}

/// Stops lane `id`. False when there's no such lane.
pub fn stop(id: u64) -> bool {
    let found = state().lanes.iter().find(|l| l.id == id).map(|l| l.cancel.store(true, Ordering::Relaxed)).is_some();
    wake();
    found
}

/// Stops every lane ("stop", Esc, going to sleep). Returns how many were running.
pub fn stop_all() -> usize {
    let n = {
        let s = state();
        for l in &s.lanes {
            l.cancel.store(true, Ordering::Relaxed);
        }
        s.lanes.len()
    };
    wake();
    n
}

/// Wakes everything waiting on a lane or on the door: something was stopped or let go.
pub fn wake() {
    CHANGED.notify_all();
    crate::door::wake();
    crate::stop_signs::wake();
    crate::updates::GAME_FETCHED.notify();
}

/// Hands words to lane `id`, read at its next step. False when there's no such lane.
pub fn tell(id: u64, words: &str) -> bool {
    let mut s = state();
    match s.lanes.iter_mut().find(|l| l.id == id) {
        Some(l) => {
            l.told.push(words.trim().to_string());
            true
        }
        None => false,
    }
}

/// Whether words wait for this thread's lane, left for [`take_told`] to read (game.rs: play hands
/// back so the main model reads them).
pub fn told_waiting() -> bool {
    let Some(id) = here() else { return false };
    state().lanes.iter().any(|l| l.id == id && !l.told.is_empty())
}

/// The words handed to this thread's lane since it last looked.
pub fn take_told() -> Vec<String> {
    let Some(id) = here() else { return vec![] };
    state().lanes.iter_mut().find(|l| l.id == id).map(|l| std::mem::take(&mut l.told)).unwrap_or_default()
}

/// Sets lane `id`'s line in the bubble. Returns every running lane's (id, line, icon), oldest
/// first.
pub fn set_line(id: u64, line: &str) -> Vec<(u64, String, String)> {
    let mut s = state();
    if let Some(l) = s.lanes.iter_mut().find(|l| l.id == id) {
        l.line = line.trim().to_string();
    }
    s.lanes.iter().map(|l| (l.id, l.line.clone(), icon_of(l))).collect()
}

/// This thread's lane now works with what icons.rs `key` shows (a service, a site, a program):
/// its bubble line starts with that icon.
pub fn set_icon(key: &str) {
    let Some(id) = here() else { return };
    if let Some(l) = state().lanes.iter_mut().find(|l| l.id == id) {
        l.icon = Some(key.to_string());
    }
}

/// Whether this thread's lane has an icon yet.
pub fn has_icon() -> bool {
    let Some(id) = here() else { return false };
    state().lanes.iter().any(|l| l.id == id && l.icon.is_some())
}

/// A lane's icon: what it works with, else its number on Projord's stand-in tile (the id the
/// main model and `<running_tasks>` know it by).
fn icon_of(l: &Lane) -> String {
    l.icon.clone().unwrap_or_else(|| crate::icons::connection_key(&l.id.to_string()))
}

/// The lane holding `thing`, if any.
pub fn holder(thing: &Thing) -> Option<u64> {
    state().held.iter().find(|(t, _)| t == thing).map(|(_, l)| *l)
}

/// The cancel switch of lane `id`.
pub fn cancel_of(id: u64) -> Option<Arc<AtomicBool>> {
    state().lanes.iter().find(|l| l.id == id).map(|l| l.cancel.clone())
}

/// A claim refused: what's in use, and by which lane.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Busy {
    pub lane: u64,
    pub request: String,
    pub things: Vec<Thing>,
}

/// The words for what's in use ("the keyboard and mouse", "Excel's Budget.xlsx").
pub fn name_of(things: &[Thing]) -> String {
    let mut names: Vec<String> = vec![];
    let hands = things.iter().any(|t| matches!(t, Thing::Keyboard | Thing::Mouse | Thing::FrontWindow | Thing::Clipboard));
    if hands {
        names.push("the keyboard and mouse".into());
    }
    for t in things {
        match t {
            Thing::Program(p) => names.push(p.clone()),
            Thing::Speakers => names.push("the speakers".into()),
            _ => {}
        }
    }
    names.dedup();
    names.join(" and ")
}

impl std::fmt::Display for Busy {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let what = name_of(&self.things);
        let verb = if what.contains(" and ") { "are" } else { "is" };
        write!(f, "{what} {verb} in use by task {} (\u{201c}{}\u{201d}).", self.lane, self.request)
    }
}

impl std::error::Error for Busy {}

/// Claims `things` for this thread's lane, held until it ends or [`release`]s them. Refused, with
/// what holds them, when another lane does. A thread with no lane claims nothing and is never
/// refused (tests, the self-test, Panoram's own steps).
pub fn claim(things: &[Thing]) -> Result<(), Busy> {
    let Some(me) = here() else { return Ok(()) };
    claim_for(me, things)
}

/// [`claim`] for lane `me`.
pub fn claim_for(me: u64, things: &[Thing]) -> Result<(), Busy> {
    let mut s = state();
    let taken: Vec<(Thing, u64)> = s.held.iter().filter(|(t, by)| *by != me && things.contains(t)).cloned().collect();
    if let Some((_, by)) = taken.first() {
        let by = *by;
        let request = s.lanes.iter().find(|l| l.id == by).map(|l| l.request.clone()).unwrap_or_default();
        return Err(Busy { lane: by, request, things: taken.into_iter().filter(|(_, l)| *l == by).map(|(t, _)| t).collect() });
    }
    let first_hands = !s.held.iter().any(|(t, by)| *by == me && HANDS.contains(t)) && things.iter().any(|t| HANDS.contains(t));
    for t in things {
        if !s.held.iter().any(|(h, _)| h == t) {
            s.held.push((t.clone(), me));
        }
    }
    let cancel = s.lanes.iter().find(|l| l.id == me).map(|l| l.cancel.clone());
    drop(s);
    // From the first time it takes the keyboard and mouse, the person's own key or click stops
    // this lane (takeover.rs), not the others.
    if first_hands {
        if let Some(c) = cancel {
            crate::takeover::hands_taken(&c);
        }
    }
    Ok(())
}

/// Takes `thing` for this thread's lane even when another lane has it (the speakers: a second
/// "play" replaces the first). Returns the lane it was taken from.
pub fn take_over(thing: Thing) -> Option<u64> {
    let me = here()?;
    let from = {
        let mut s = state();
        let from = s.held.iter().find(|(t, by)| *t == thing && *by != me).map(|(_, by)| *by);
        s.held.retain(|(t, _)| *t != thing);
        s.held.push((thing, me));
        from
    };
    wake();
    from
}

/// Lets go of `things` held by this thread's lane, before it ends (a player that stops but leaves
/// its lane running: skill.rs's autoplay can hand the keyboard back this way).
#[allow(dead_code)]
pub fn release(things: &[Thing]) {
    let Some(me) = here() else { return };
    state().held.retain(|(t, by)| !(*by == me && things.contains(t)));
    wake();
}

/// What became of a wait on another lane.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Waited {
    /// It ended.
    Ended,
    /// It let go of everything it held.
    Freed,
    /// The waiting lane was stopped first.
    Stopped,
    /// There's no such lane (it had already ended, or never ran).
    NoSuchLane,
}

/// Waits until lane `id` ends or holds nothing, or `cancel` is set. An event wait: whatever ends a
/// lane, lets go or stops one notifies it.
pub fn wait_for(id: u64, cancel: &AtomicBool) -> Waited {
    let mut s = state();
    if !s.lanes.iter().any(|l| l.id == id) {
        return Waited::NoSuchLane;
    }
    loop {
        if cancel.load(Ordering::Relaxed) {
            return Waited::Stopped;
        }
        if !s.lanes.iter().any(|l| l.id == id) {
            return Waited::Ended;
        }
        if !s.held.iter().any(|(_, by)| *by == id) {
            return Waited::Freed;
        }
        s = CHANGED.wait(s).unwrap_or_else(|e| e.into_inner());
    }
}

// ───────────────────────────── State kept per lane ─────────────────────────────

/// Something each task keeps for itself (its reply's icons, a previewed fill, the signs it met),
/// kept under its lane's id so two lanes never read or overwrite each other's. Read and written
/// like a `Mutex<T>` through [`Scoped::with`]: the slot is this thread's lane's. A thread with no
/// lane (the screen watcher, the input hook, tests) gets the lane holding the keyboard and mouse
/// when it has a slot, else the newest lane with one, else a slot of its own. Slots of lanes that
/// ended go the next time any slot is used.
pub struct Scoped<T> {
    slots: Mutex<Vec<(u64, T)>>,
}

impl<T: Default> Scoped<T> {
    pub const fn new() -> Scoped<T> {
        Scoped { slots: Mutex::new(Vec::new()) }
    }

    fn slot<'a>(slots: &'a mut Vec<(u64, T)>) -> &'a mut T {
        let running: Vec<u64> = state().lanes.iter().map(|l| l.id).collect();
        let key = here().unwrap_or_else(|| {
            let holder = holder(&Thing::Keyboard).filter(|h| slots.iter().any(|(k, _)| k == h));
            holder.or_else(|| slots.iter().rev().map(|(k, _)| *k).find(|k| running.contains(k))).unwrap_or(0)
        });
        slots.retain(|(k, _)| *k == 0 || *k == key || running.contains(k));
        let at = match slots.iter().position(|(k, _)| *k == key) {
            Some(i) => i,
            None => {
                slots.push((key, T::default()));
                slots.len() - 1
            }
        };
        &mut slots[at].1
    }

    /// Runs `f` on this thread's lane's value.
    pub fn with<R>(&self, f: impl FnOnce(&mut T) -> R) -> R {
        let mut g = self.slots.lock().unwrap_or_else(|e| e.into_inner());
        f(Self::slot(&mut g))
    }

    /// This lane's value, taken, leaving the default.
    pub fn take(&self) -> T {
        self.with(std::mem::take)
    }

    /// Waits on `cv` until `f` returns Some for this lane's value. Whatever changes the value
    /// notifies `cv`; a stop notifies it too ([`wake`]).
    pub fn wait<R>(&self, cv: &Condvar, mut f: impl FnMut(&mut T) -> Option<R>) -> R {
        let mut g = self.slots.lock().unwrap_or_else(|e| e.into_inner());
        loop {
            if let Some(r) = f(Self::slot(&mut g)) {
                return r;
            }
            g = cv.wait(g).unwrap_or_else(|e| e.into_inner());
        }
    }
}

/// Something a task leaves for the tasks after it (a previewed fill the user says yes to next, the
/// last fill to undo). A running task sees its own; another running task never touches it; once
/// the task that left it has ended, the next task takes it over. Newest first among those.
pub struct Handed<T> {
    items: Mutex<Vec<(u64, T)>>,
}

impl<T> Handed<T> {
    pub const fn new() -> Handed<T> {
        Handed { items: Mutex::new(Vec::new()) }
    }

    fn mine(items: &[(u64, T)]) -> Option<usize> {
        let me = here().unwrap_or(0);
        if let Some(i) = items.iter().rposition(|(k, _)| *k == me) {
            return Some(i);
        }
        let running: Vec<u64> = state().lanes.iter().map(|l| l.id).collect();
        items.iter().rposition(|(k, _)| !running.contains(k))
    }

    /// Leaves `item` for this lane, in place of what it left before.
    pub fn put(&self, item: T) {
        let me = here().unwrap_or(0);
        let mut g = self.items.lock().unwrap_or_else(|e| e.into_inner());
        g.retain(|(k, _)| *k != me);
        g.push((me, item));
    }

    /// Runs `f` on what this lane may use, if anything.
    pub fn with<R>(&self, f: impl FnOnce(Option<&mut T>) -> R) -> R {
        let mut g = self.items.lock().unwrap_or_else(|e| e.into_inner());
        match Self::mine(&g) {
            Some(i) => f(Some(&mut g[i].1)),
            None => f(None),
        }
    }

    /// Takes what this lane may use, if anything.
    pub fn take(&self) -> Option<T> {
        let mut g = self.items.lock().unwrap_or_else(|e| e.into_inner());
        Self::mine(&g).map(|i| g.remove(i).1)
    }
}

// ───────────────────────────── The main model's tools ─────────────────────────────

/// Stop one running task, by its id.
pub const STOP_TOOL: &str = "task_stop";
/// Hand words to a running task, read at its next step.
pub const TELL_TOOL: &str = "task_tell";
/// Wait until a running task ends or lets go of what it holds.
pub const WAIT_TOOL: &str = "task_wait";
/// The tools' descriptions are the open model's (descriptions/), written from this code.
pub const UNWRITTEN: &str = "(description not written yet)";

/// The three tools: (name, description, JSON schema).
pub fn tools() -> Vec<(&'static str, String, serde_json::Value)> {
    let id = serde_json::json!({ "type": "integer" });
    vec![
        (STOP_TOOL, UNWRITTEN.into(), serde_json::json!({ "type": "object", "properties": { "id": id }, "required": ["id"] })),
        (TELL_TOOL, UNWRITTEN.into(), serde_json::json!({ "type": "object", "properties": { "id": id, "words": { "type": "string" } }, "required": ["id", "words"] })),
        (WAIT_TOOL, UNWRITTEN.into(), serde_json::json!({ "type": "object", "properties": { "id": id }, "required": ["id"] })),
    ]
}

/// The running tasks besides this thread's own, for the main model's request: one line each with
/// its id, what it was asked, what it holds and what it's doing now. None when nothing else runs.
pub fn others_note() -> Option<String> {
    let me = here();
    let lines: Vec<String> = running()
        .into_iter()
        .filter(|r| Some(r.id) != me)
        .map(|r| {
            let holds = if r.holds.is_empty() { "nothing".to_string() } else { name_of(&r.holds) };
            format!("{} | {} | holds {} | {} | {} s", r.id, r.request, holds, if r.line.is_empty() { "-" } else { &r.line }, r.seconds)
        })
        .collect();
    (!lines.is_empty()).then(|| format!("<running_tasks>\n{}\n</running_tasks>\n", lines.join("\n")))
}

/// Runs one of the three tools for this thread's lane. `cancel`: the calling lane's switch, which
/// ends a wait. Ok: what happened; Err: why it wasn't done.
pub fn run_tool(name: &str, input: &serde_json::Value, cancel: &AtomicBool) -> Result<String, String> {
    let Some(id) = input["id"].as_u64() else { return Err("Not done: give the task's id.".into()) };
    if Some(id) == here() {
        return Err(format!("Not done: task {id} is this one."));
    }
    let missing = || format!("Not done: no task {id} is running.");
    match name {
        STOP_TOOL => {
            if stop(id) {
                Ok(format!("Task {id} stopped."))
            } else {
                Err(missing())
            }
        }
        TELL_TOOL => {
            let words = input["words"].as_str().unwrap_or("").trim();
            if words.is_empty() {
                return Err("Not done: give the words.".into());
            }
            if tell(id, words) {
                Ok(format!("Task {id} gets these words at its next step."))
            } else {
                Err(missing())
            }
        }
        WAIT_TOOL => match wait_for(id, cancel) {
            Waited::Ended => Ok(format!("Task {id} ended.")),
            Waited::Freed => Ok(format!("Task {id} let go of what it held.")),
            Waited::Stopped => Err("Not done: this task was stopped while it waited.".into()),
            Waited::NoSuchLane => Err(missing()),
        },
        _ => Err(format!("Not done: {name} isn't one of the task tools.")),
    }
}

/// The words handed to this lane (`task_tell`), for its next step's request. None when there are
/// none.
pub fn told_note() -> Option<String> {
    let told = take_told();
    (!told.is_empty()).then(|| format!("<told_meanwhile>{}</told_meanwhile>", told.join(" | ")))
}

/// Tests that use the lane list take turns.
#[cfg(test)]
pub static TEST_LANES: Mutex<()> = Mutex::new(());

#[cfg(test)]
mod tests {
    use super::*;

    fn lane(request: &str) -> (u64, Arc<AtomicBool>) {
        let c = Arc::new(AtomicBool::new(false));
        (open(request, c.clone()), c)
    }

    /// Two tasks running at once each keep their own reply icons, previewed fill and acting
    /// record: neither reads, takes or overwrites the other's.
    #[test]
    fn two_lanes_keep_their_own_task_state() {
        let _t = TEST_LANES.lock().unwrap_or_else(|e| e.into_inner());
        let (sheet, _) = lane("fill the March sheet");
        let (mail, _) = lane("tidy my inbox");
        let start = std::sync::Barrier::new(2);
        let done = std::sync::Barrier::new(2);
        let run = |me: u64, service: &str, site: &str, file: &str, rows: usize, actor: &str| {
            let _lane = enter(me);
            let _acting = crate::actor::acting(actor);
            crate::connectors::note_used(service);
            crate::ask::looked_up_for_test(site);
            crate::sheets::preview_for_test(file, rows);
            start.wait();
            // Both tasks have written their state; each reads back only its own.
            let current = crate::actor::current();
            let note = crate::sheets::state_note().unwrap_or_default();
            done.wait();
            let used = crate::connectors::take_used();
            let looked = crate::ask::take_looked_up().map(|(s, _)| s).unwrap_or_default();
            (current, note, used, looked)
        };
        let (a, b) = std::thread::scope(|s| {
            let a = s.spawn(|| run(sheet, "excel", "example.com", "march.csv", 3, "model-a"));
            let b = s.spawn(|| run(mail, "gmail", "example.org", "inbox.csv", 5, "model-b"));
            (a.join().unwrap(), b.join().unwrap())
        });
        assert_eq!(a.0.as_deref(), Some("model-a"));
        assert_eq!(b.0.as_deref(), Some("model-b"));
        assert!(a.1.contains("3 rows into march.csv") && !a.1.contains("inbox"), "{}", a.1);
        assert!(b.1.contains("5 rows into inbox.csv") && !b.1.contains("march"), "{}", b.1);
        assert_eq!(a.2, vec![crate::icons::connection_key("excel")]);
        assert_eq!(b.2, vec![crate::icons::connection_key("gmail")]);
        assert_eq!(a.3, vec!["example.com".to_string()]);
        assert_eq!(b.3, vec!["example.org".to_string()]);
        // Both ended: the next task takes over the newest fill left behind.
        assert!(crate::sheets::state_note().is_some_and(|n| n.contains("rows into")));
        crate::sheets::clear_for_test();
    }

    /// A second task needing the keyboard is refused, with what holds it and why; once the first
    /// lets go, it gets it.
    #[test]
    fn second_task_on_the_keyboard_is_refused_with_its_reason() {
        let _t = TEST_LANES.lock().unwrap_or_else(|e| e.into_inner());
        let (game, _) = lane("play Minecraft");
        let (other, _) = lane("type my notes");
        assert_eq!(claim_for(game, HANDS), Ok(()));
        let busy = claim_for(other, &[Thing::Keyboard]).unwrap_err();
        assert_eq!(busy.lane, game);
        assert_eq!(busy.to_string(), "the keyboard and mouse are in use by task ".to_string() + &game.to_string() + " (\u{201c}play Minecraft\u{201d}).");
        close(game);
        assert_eq!(claim_for(other, &[Thing::Keyboard]), Ok(()));
        close(other);
        assert_eq!(holder(&Thing::Keyboard), None, "an ended lane holds nothing");
    }

    /// Two lanes in different programs run together; two on the same document, the second is
    /// refused with the document's name and the task holding it.
    #[test]
    fn programs_and_documents_are_one_lane_at_a_time() {
        let _t = TEST_LANES.lock().unwrap_or_else(|e| e.into_inner());
        let (march, _) = lane("fill the March sheet");
        let (mail, _) = lane("tidy my inbox");
        let budget = Thing::Program("Excel's Budget.xlsx".into());
        assert_eq!(claim_for(march, std::slice::from_ref(&budget)), Ok(()));
        assert_eq!(claim_for(mail, &[Thing::Program("Gmail".into())]), Ok(()), "different programs run together");
        let (april, _) = lane("fill the April sheet");
        let busy = claim_for(april, std::slice::from_ref(&budget)).unwrap_err();
        assert!(busy.to_string().starts_with("Excel's Budget.xlsx is in use by task"), "{busy}");
        assert!(busy.to_string().contains("fill the March sheet"));
        for l in [march, mail, april] {
            close(l);
        }
    }

    /// Two tasks that claim nothing (a search, a recipe from memory) run side by side.
    #[test]
    fn tasks_with_no_claims_run_together() {
        let _t = TEST_LANES.lock().unwrap_or_else(|e| e.into_inner());
        let (a, _) = lane("search the web for flights");
        let (b, _) = lane("what's the crafting table recipe");
        let both = running();
        assert!(both.iter().any(|r| r.id == a) && both.iter().any(|r| r.id == b));
        assert!(both.iter().all(|r| r.holds.is_empty()));
        close(a);
        close(b);
    }

    /// A spoken "stop" (and Esc) stops every lane; stopping one by its id leaves the rest.
    #[test]
    fn stop_stops_every_lane_and_one_stops_one() {
        let _t = TEST_LANES.lock().unwrap_or_else(|e| e.into_inner());
        let (a, ca) = lane("play Minecraft");
        let (b, cb) = lane("search the web");
        assert!(stop(b));
        assert!(cb.load(Ordering::Relaxed) && !ca.load(Ordering::Relaxed));
        assert!(stop_all() >= 2);
        assert!(ca.load(Ordering::Relaxed));
        close(a);
        close(b);
        assert!(!stop(a), "an ended lane can't be stopped");
    }

    /// task_wait wakes when the lane it waits on lets go, with no timer.
    #[test]
    fn a_freed_claim_wakes_its_waiter() {
        let _t = TEST_LANES.lock().unwrap_or_else(|e| e.into_inner());
        let (game, _) = lane("play Minecraft");
        claim_for(game, HANDS).unwrap();
        let (waiter, wc) = lane("type my notes");
        let h = std::thread::spawn(move || wait_for(game, &wc));
        std::thread::sleep(std::time::Duration::from_millis(50));
        assert!(!h.is_finished(), "waits while the claim is held");
        as_lane(Some(game), || release(HANDS));
        assert_eq!(h.join().unwrap(), Waited::Freed);
        // Stopping the waiter wakes it too.
        claim_for(game, HANDS).unwrap();
        let wc = cancel_of(waiter).unwrap();
        let h = std::thread::spawn(move || wait_for(game, &wc));
        stop(waiter);
        assert_eq!(h.join().unwrap(), Waited::Stopped);
        close(game);
        close(waiter);
        assert_eq!(wait_for(game, &AtomicBool::new(false)), Waited::NoSuchLane);
    }

    /// The speakers aren't refused: a second "play" takes them over.
    #[test]
    fn a_second_play_takes_the_speakers() {
        let _t = TEST_LANES.lock().unwrap_or_else(|e| e.into_inner());
        let (a, _) = lane("play some jazz");
        let (b, _) = lane("play the news");
        as_lane(Some(a), || take_over(Thing::Speakers));
        assert_eq!(as_lane(Some(b), || take_over(Thing::Speakers)), Some(a));
        assert_eq!(holder(&Thing::Speakers), Some(b));
        close(a);
        close(b);
    }

    /// Words handed to a lane are read once, by that lane.
    #[test]
    fn told_words_reach_their_lane_once() {
        let _t = TEST_LANES.lock().unwrap_or_else(|e| e.into_inner());
        let (a, _) = lane("rename the files");
        assert!(tell(a, "no, the other folder"));
        assert!(take_told().is_empty(), "a thread with no lane reads nothing");
        assert_eq!(as_lane(Some(a), take_told), vec!["no, the other folder".to_string()]);
        assert!(as_lane(Some(a), take_told).is_empty());
        close(a);
    }

    /// The three tools: stop one task by id, hand it words, wait for it; never on itself.
    #[test]
    fn the_task_tools_stop_tell_and_wait() {
        let _t = TEST_LANES.lock().unwrap_or_else(|e| e.into_inner());
        let (game, gc) = lane("play Minecraft");
        let (me, mc) = lane("what's the crafting table recipe");
        let never = AtomicBool::new(false);
        let note = as_lane(Some(me), others_note).unwrap();
        assert!(note.contains(&format!("{game} | play Minecraft | holds nothing")), "{note}");
        assert!(!note.contains("crafting table"), "a task isn't listed to itself");
        assert!(as_lane(Some(me), || run_tool(STOP_TOOL, &serde_json::json!({ "id": me }), &never)).is_err());
        assert!(as_lane(Some(me), || run_tool(TELL_TOOL, &serde_json::json!({ "id": game, "words": "build a house" }), &never)).is_ok());
        assert_eq!(as_lane(Some(game), told_note).unwrap(), "<told_meanwhile>build a house</told_meanwhile>");
        // A wait on a task holding nothing returns at once.
        assert_eq!(as_lane(Some(me), || run_tool(WAIT_TOOL, &serde_json::json!({ "id": game }), &never)), Ok(format!("Task {game} let go of what it held.")));
        assert!(as_lane(Some(me), || run_tool(STOP_TOOL, &serde_json::json!({ "id": game }), &never)).is_ok());
        assert!(gc.load(Ordering::Relaxed) && !mc.load(Ordering::Relaxed));
        close(game);
        assert!(as_lane(Some(me), || run_tool(STOP_TOOL, &serde_json::json!({ "id": game }), &never)).is_err());
        close(me);
    }
}

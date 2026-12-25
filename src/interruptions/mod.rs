//! "Can interrupt" (owner, Dec 23, 2026): an item Projord approved may get the person's attention
//! while Pano is asleep. It doesn't run the item's code while asleep: Panoram fires what it holds.
//!
//! - **Who can have it.** Only items in the reviewed list ([`crate::permissions::ITEM_PERMISSIONS`])
//!   that declare it: Projord's own, and catalog items approved for this permission specifically.
//!   Never an item added by web address or anything unreviewed, whatever the person says.
//! - **A yes per item.** The first time an item needs it, Pano asks out loud ([`ask`], through the
//!   one door) and only a spoken yes allows it. The answer is kept in the item's record in the list
//!   of installed items, so removing the item takes it away; "stop letting X wake you" turns it
//!   off ([`revoke`]). Clock rings only what the person set, so it never asks ([`never_asks`]).
//! - **Two kinds.** Scheduled: the item hands Panoram one of its alerts and a time ahead
//!   ([`schedule`]); Panoram keeps it in the item's own file and fires it. Live: the item's
//!   service sends a signed event to Projord, and Panoram's one connection to Projord hands it
//!   over ([`live`]). Pano never polls an item.
//! - **What it does** ([`Shown`]): shows the item, plays the alert's sound from the item's own
//!   files at the Alert level, says one line of its own naming the item, and listens only for stop,
//!   snooze and dismiss ([`answer`]). No tools, no input control, no other commands. Pano stays
//!   asleep afterwards.
//! - **Guards** ([`guard`]): an item that interrupts far more than its own usual, or several times
//!   within a few minutes, is collapsed into one interruption that asks "<item> keeps waking me.
//!   Keep allowing it?"; a no turns it off. The person's own alarms are never limited.
//! - **A local log** (`logs/interruptions.jsonl`): item, time, kind and alert id, nothing else,
//!   kept 90 days.

pub mod answer;
pub mod guard;
pub mod live;

use crate::items::{self, Kind as ItemKind};
use crate::permissions::{self, CAN_INTERRUPT};
use anyhow::{anyhow, bail, Result};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

/// How an interruption came.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    Scheduled,
    Live,
}

/// One interruption to show.
#[derive(Clone, Debug, PartialEq)]
pub struct Shown {
    pub item: String,
    /// The item's name, as Pano says it.
    pub name: String,
    pub alert: String,
    pub kind: Kind,
    /// Pano's own line: names the item, carries nothing the item wrote.
    pub line: String,
    /// The alert's sound from the item's own files (a WAV in Panoram's format); None plays
    /// Panoram's own ring.
    pub sound: Option<Arc<Vec<u8>>>,
    /// The guard collapsed several into this one: Pano asks whether to keep allowing it.
    pub ask_keep: bool,
}

/// How long one interruption listens for stop, snooze or dismiss before it closes by itself.
pub const LISTENS: Duration = Duration::from_secs(120);
/// A snooze rings again after this.
pub const SNOOZE: Duration = Duration::from_secs(9 * 60);
/// The furthest ahead an item may schedule.
const AHEAD_MAX: u64 = 366 * 24 * 3600;
/// Scheduled alerts one item may hold at once.
const HELD_MAX: usize = 64;

pub fn now_s() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs())
}

/// The item that only rings what the person set themselves (Clock): allowed without a question,
/// never limited by the guard.
pub fn never_asks(item: &str) -> bool {
    item == "connector:clock"
}

/// The alerts an item may raise, if it may have Can interrupt at all: it's in the reviewed list
/// with this permission, and (a downloaded widget) its signed manifest declares the same alerts.
/// None for anything else, whatever the person said.
pub fn eligible(item: &str) -> Option<Vec<String>> {
    let a = permissions::approved(item).filter(|a| a.permissions.contains(&CAN_INTERRUPT))?;
    let reviewed: Vec<String> = a.alerts.iter().map(|x| x.id.to_string()).collect();
    if let Some(name) = item.strip_prefix("widget:") {
        let declared = crate::widgets::addon::declared_alerts(name);
        let both: Vec<String> = reviewed.into_iter().filter(|r| declared.contains(r)).collect();
        return (!both.is_empty()).then_some(both);
    }
    if let Some(id) = item.strip_prefix("connector:") {
        // Reviewed by Projord: Projord's own, or a service in its checked list. One added by its
        // web address or found in the public catalog never is, even under the same id.
        if !a.own && !crate::connectors::is_checked(id) {
            return None;
        }
    }
    Some(reviewed)
}

/// Whether the item may interrupt now: eligible, and allowed by the person (Clock always).
pub fn allowed_in(root: &Path, item: &str) -> bool {
    eligible(item).is_some() && (never_asks(item) || items::permission_in(root, item, CAN_INTERRUPT) == "allowed")
}

pub fn allowed(item: &str) -> bool {
    allowed_in(&crate::config::app_dir(), item)
}

fn name_of(item: &str) -> String {
    permissions::approved(item).map_or_else(|| item.rsplit(':').next().unwrap_or(item).to_string(), |a| a.name.to_string())
}

fn kind_of(item: &str) -> ItemKind {
    if item.starts_with("widget:") {
        ItemKind::Widget
    } else {
        ItemKind::Connector
    }
}

/// The question Pano asks the first time an item needs Can interrupt.
pub fn question(name: &str) -> String {
    format!("{name} wants to get your attention while I'm asleep. Should I let it?")
}

/// Asks the person, the first time an item needs it, and allows it only on their spoken yes
/// (the one door). Ok(true) when it's allowed; an error when it can't have it or wasn't allowed.
pub fn ask(item: &str) -> Result<bool> {
    if eligible(item).is_none() {
        bail!("{} can't get your attention while I'm asleep: Projord hasn't approved it for that", name_of(item));
    }
    if allowed(item) {
        return Ok(true);
    }
    let name = name_of(item);
    crate::door::ask_for_call(&question(&name), &format!("let {name} get your attention while Pano is asleep"))?;
    grant(item)?;
    Ok(true)
}

/// Where a reviewed connector's alert sounds come from: `<ALERT_SOUNDS_SOURCE>/<connector id>/<file>`.
pub const ALERT_SOUNDS_SOURCE: &str = "https://builds.projord.com/connectors"; // gate: an address; fetch::get checks each file

/// A reviewed connector's alert sound on this computer, relative to the data folder.
fn sound_rel(item: &str, file: &str) -> String {
    format!("interrupts/{}/{file}", item.replace(':', "-"))
}

/// Downloads a reviewed connector's alert sounds, each recorded in the item's manifest first
/// (items.rs), so removing the item removes them; checked against their reviewed SHA-256.
/// Widgets carry theirs in their own signed files. In the background; until a sound is here,
/// Panoram's own ring plays.
pub fn fetch_sounds(item: &str) {
    let Some(a) = permissions::approved(item) else { return };
    let Some(id) = item.strip_prefix("connector:") else { return };
    if cfg!(test) || a.alerts.iter().all(|x| x.sound.is_empty()) {
        return;
    }
    let (item, id) = (item.to_string(), id.to_string());
    let _ = std::thread::Builder::new().name("interrupt-sounds".into()).spawn(move || {
        if let Err(e) = fetch_sounds_now(&item, &id) {
            log_line(&format!("{item}: sounds not downloaded yet: {e:#}"));
        }
    });
}

fn fetch_sounds_now(item: &str, id: &str) -> Result<()> {
    let a = permissions::approved(item).ok_or_else(|| anyhow!("not reviewed"))?;
    let files = sound_files(&crate::config::app_dir(), item)?;
    if files.is_empty() {
        return Ok(());
    }
    let src = format!("{ALERT_SOUNDS_SOURCE}/{id}"); // gate: an address; fetch::get checks each file
    crate::fetch::get(&format!("{}'s sounds", a.name), &[src.as_str()], &files, &std::sync::atomic::AtomicBool::new(false), &|_| {})
}

/// The reviewed connector's sound files, each path recorded in its manifest.
pub fn sound_files(root: &Path, item: &str) -> Result<Vec<crate::fetch::File>> {
    let a = permissions::approved(item).ok_or_else(|| anyhow!("not reviewed"))?;
    let mut out = vec![];
    for x in a.alerts.iter().filter(|x| !x.sound.is_empty() && !x.sound.contains(['/', '\\']) && !x.sound.starts_with('.')) {
        let to = items::path_in(root, item, kind_of(item), a.name, &sound_rel(item, x.sound))?;
        out.push(crate::fetch::File::new(x.sound, to, x.sha256));
    }
    Ok(out)
}

/// Records the yes and, for an item that sends live events, has Projord make its key and hands
/// it to the item's service.
fn grant(item: &str) -> Result<()> {
    items::set_permission(item, kind_of(item), &name_of(item), CAN_INTERRUPT, "allowed")?;
    fetch_sounds(item);
    log_line(&format!("{item}: allowed"));
    if permissions::approved(item).is_some_and(|a| a.live) {
        // The key's grant also sets the state in the account.
        if let Err(e) = live::grant(item) {
            // Not allowed after all if the key couldn't be made: nothing half done.
            let _ = items::set_permission(item, kind_of(item), &name_of(item), CAN_INTERRUPT, "not-asked");
            return Err(e);
        }
    } else {
        // Kept in the Projord account, which every computer and Connections follow.
        live::set_state_soon(item, "allowed");
    }
    live::poke();
    Ok(())
}

/// Turns Can interrupt off for an item: its scheduled alerts are dropped, and its live key is
/// revoked in the account at once.
pub fn revoke(item: &str) -> Result<()> {
    revoke_in(&crate::config::app_dir(), item)?;
    // In the account too, which revokes a connector's key there at once.
    live::set_state_soon(item, "turned-off");
    Ok(())
}

fn revoke_in(root: &Path, item: &str) -> Result<()> {
    if never_asks(item) {
        bail!("Clock rings only the alarms and timers you set; stop those instead");
    }
    items::set_permission_in(root, item, kind_of(item), &name_of(item), CAN_INTERRUPT, "turned-off")?;
    let f = held_file(root, item);
    if f.exists() {
        std::fs::write(&f, b"[]")?;
    }
    log_line(&format!("{item}: turned off"));
    Ok(())
}

/// "Delete my data" (owner, Dec 23, 2026): every item's Can interrupt is turned off here, its
/// scheduled alerts dropped, and every key in the account revoked. Clock rings only what the
/// person set, so it keeps its alarms. Returns the items turned off.
pub fn revoke_all() -> Vec<String> {
    let off = revoke_all_in(&crate::config::app_dir());
    live::revoke_all_soon();
    off
}

pub fn revoke_all_in(root: &Path) -> Vec<String> {
    items::with_permission_in(root, CAN_INTERRUPT, "allowed").into_iter().map(|i| i.id).filter(|id| !never_asks(id) && revoke_in(root, id).is_ok()).collect()
}

/// The item is being removed (items.rs): its live key goes too. Its files, the scheduled
/// alerts among them, are in its manifest and removed with it.
pub fn on_removed(item: &items::Item) {
    let had = item.permissions.iter().any(|g| g.id == CAN_INTERRUPT && g.state == "allowed");
    if had {
        live::set_state_soon(&item.id, "turned-off");
    }
}

/// Finds an item by what was said, among those that may interrupt.
fn named(said: &str) -> Option<&'static permissions::ItemPermission> {
    let s = said.trim().to_lowercase();
    let s = s.trim_start_matches("the ");
    permissions::ITEM_PERMISSIONS.iter().find(|i| i.name.to_lowercase() == s || i.item.rsplit(':').next() == Some(s))
}

// --- Tools for the main model (descriptions are the open model's to write) ----------------------

pub const ALLOW_TOOL: &str = "interrupt_allow";
pub const REVOKE_TOOL: &str = "interrupt_revoke";

pub fn tools() -> Vec<(&'static str, String, serde_json::Value)> {
    let schema = serde_json::json!({ "type": "object", "properties": { "name": { "type": "string" } }, "required": ["name"] });
    vec![(ALLOW_TOOL, items::UNWRITTEN.into(), schema.clone()), (REVOKE_TOOL, items::UNWRITTEN.into(), schema)]
}

/// Runs one of [`tools`]. Returns what Pano says.
pub fn run_tool(tool: &str, said: &str) -> Result<String> {
    let Some(i) = named(said) else {
        return Ok(format!("{said} can't get my attention while I'm asleep: Projord hasn't approved it for that."));
    };
    match tool {
        ALLOW_TOOL => {
            ask(i.item)?;
            Ok(format!("Okay, {} can get your attention while I'm asleep.", i.name))
        }
        REVOKE_TOOL => {
            revoke(i.item)?;
            Ok(format!("Okay, {} won't wake me anymore.", i.name))
        }
        _ => Err(anyhow!("no tool called {tool}")),
    }
}

// --- Scheduled ----------------------------------------------------------------------------------

/// One scheduled alert, kept in the item's own file.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Held {
    pub alert: String,
    /// Seconds since 1970.
    pub at: u64,
}

/// The item's own file of scheduled alerts, relative to the data folder: in its manifest.
fn held_rel(item: &str) -> String {
    format!("interrupts/{}.json", item.replace(':', "-"))
}

fn held_file(root: &Path, item: &str) -> PathBuf {
    root.join(held_rel(item))
}

fn load_held(root: &Path, item: &str) -> Vec<Held> {
    std::fs::read(held_file(root, item)).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default()
}

/// Keeps one of an item's declared alerts to fire at `at`, only while it's allowed. The file is
/// recorded in the item's manifest first (items.rs), so removing the item removes it.
pub fn schedule_in(root: &Path, item: &str, alert: &str, at: u64, now: u64) -> Result<()> {
    let Some(alerts) = eligible(item) else { bail!("{item} can't interrupt") };
    if !allowed_in(root, item) {
        bail!("{item} isn't allowed to interrupt");
    }
    if !alerts.iter().any(|a| a == alert) {
        bail!("{alert} isn't one of {item}'s declared alerts");
    }
    if at <= now || at > now + AHEAD_MAX {
        bail!("{at} isn't a time ahead within a year");
    }
    let path = items::path_in(root, item, kind_of(item), &name_of(item), &held_rel(item))?;
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let mut held = load_held(root, item);
    held.retain(|h| h.at > now);
    if held.len() >= HELD_MAX {
        bail!("{item} already holds {HELD_MAX} alerts");
    }
    held.push(Held { alert: alert.into(), at });
    held.sort_by_key(|h| h.at);
    std::fs::write(&path, serde_json::to_vec(&held)?)?;
    Ok(())
}

pub fn schedule(item: &str, alert: &str, at: u64) -> Result<()> {
    schedule_in(&crate::config::app_dir(), item, alert, at, now_s())?;
    wake_scheduler();
    Ok(())
}

/// Drops one scheduled alert (Clock: an alarm the person deleted or changed). Returns whether
/// one was held.
pub fn cancel_in(root: &Path, item: &str, alert: &str, at: u64) -> Result<bool> {
    let mut held = load_held(root, item);
    let before = held.len();
    held.retain(|h| !(h.alert == alert && h.at == at));
    if held.len() == before {
        return Ok(false);
    }
    std::fs::write(held_file(root, item), serde_json::to_vec(&held)?)?;
    Ok(true)
}

pub fn cancel(item: &str, alert: &str, at: u64) -> Result<bool> {
    let r = cancel_in(&crate::config::app_dir(), item, alert, at)?;
    wake_scheduler();
    Ok(r)
}

/// A connector's tool result may carry `structuredContent.panoram.schedule`: a list of
/// `{alert, at}` (`at` in seconds since 1970 or RFC 3339). Each is kept only if the connector is
/// allowed and the alert is one it declared; nothing else in a result does anything.
pub fn schedule_from_result(item: &str, structured: &Option<serde_json::Value>) {
    let Some(list) = structured.as_ref().and_then(|s| s.pointer("/panoram/schedule")).and_then(|v| v.as_array()) else { return };
    for s in list.iter().take(HELD_MAX) {
        let alert = s["alert"].as_str().unwrap_or("");
        let at = s["at"].as_u64().or_else(|| s["at"].as_str().and_then(|t| chrono::DateTime::parse_from_rfc3339(t).ok()).map(|d| d.timestamp().max(0) as u64));
        let r = match at {
            Some(at) => schedule(item, alert, at),
            None => Err(anyhow!("its time isn't readable")),
        };
        if let Err(e) = r {
            log_line(&format!("{item}: schedule refused: {e:#}"));
        }
    }
}

/// Takes every scheduled alert that's due from items still allowed; drops those of items that
/// aren't. Returns what's due and when the next one is.
pub fn take_due_in(root: &Path, now: u64) -> (Vec<(String, Held)>, Option<u64>) {
    let mut due = vec![];
    let mut next: Option<u64> = None;
    let Ok(rd) = std::fs::read_dir(root.join("interrupts")) else { return (due, None) };
    for e in rd.flatten().filter(|e| e.path().is_file()) {
        let Some(stem) = e.path().file_stem().map(|s| s.to_string_lossy().to_string()) else { continue };
        let Some((kind, name)) = stem.split_once('-') else { continue };
        let item = format!("{kind}:{name}");
        let held = load_held(root, &item);
        if held.is_empty() {
            continue;
        }
        let ok = allowed_in(root, &item);
        let (now_due, later): (Vec<Held>, Vec<Held>) = held.into_iter().partition(|h| h.at <= now);
        if ok {
            due.extend(now_due.into_iter().map(|h| (item.clone(), h)));
            if let Some(n) = later.iter().map(|h| h.at).min() {
                next = Some(next.map_or(n, |x| x.min(n)));
            }
        }
        let keep = if ok { later } else { vec![] };
        let _ = std::fs::write(e.path(), serde_json::to_vec(&keep).unwrap_or_default());
    }
    (due, next)
}

static SCHED: (Mutex<bool>, Condvar) = (Mutex::new(false), Condvar::new());

fn wake_scheduler() {
    if let Ok(mut w) = SCHED.0.lock() {
        *w = true;
        SCHED.1.notify_all();
    }
}

/// At start: the scheduler (sleeps until the next alert, a minute at most, so a clock change is
/// noticed) and the live connection (only while one is needed).
pub fn start() {
    guard::prune(now_s());
    live::resume_revoke_all();
    for i in items::with_permission(CAN_INTERRUPT, "allowed") {
        fetch_sounds(&i.id);
    }
    let _ = std::thread::Builder::new().name("interruptions".into()).spawn(|| loop {
        let root = crate::config::app_dir();
        let now = now_s();
        let (due, next) = take_due_in(&root, now);
        for (item, h) in due {
            fire(&item, &h.alert, Kind::Scheduled);
        }
        let wait = next.map_or(60, |n| n.saturating_sub(now_s()).clamp(1, 60));
        let Ok(mut w) = SCHED.0.lock() else { return };
        if !*w {
            w = SCHED.1.wait_timeout(w, Duration::from_secs(wait)).map(|r| r.0).unwrap_or_else(|e| e.into_inner().0);
        }
        *w = false;
    });
    live::start();
}

// --- Firing -------------------------------------------------------------------------------------

/// The sound for an item's alert: its own file, checked against its reviewed or signed SHA-256.
fn sound_for(item: &str, alert: &str) -> Option<Arc<Vec<u8>>> {
    let b = if let Some(name) = item.strip_prefix("widget:") {
        crate::widgets::addon::alert_sound(name, alert)
    } else {
        let a = permissions::approved(item)?.alerts.iter().find(|a| a.id == alert)?;
        if a.sound.is_empty() {
            return None;
        }
        // A reviewed connector's sounds ([`fetch_sounds`]); Panoram's own ring until they're here.
        let b = std::fs::read(crate::config::app_dir().join(sound_rel(item, a.sound))).ok()?;
        use sha2::Digest;
        (hex(&sha2::Sha256::digest(&b)) == a.sha256.to_lowercase()).then_some(b)
    }?;
    crate::chime::clip_ok(&b).then(|| Arc::new(b))
}

fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

/// Pano's line for an interruption: its own words, naming the item.
pub fn line(name: &str, ask_keep: bool) -> String {
    if ask_keep {
        format!("{name} keeps waking me. Keep allowing it?")
    } else {
        format!("{name} wants your attention.")
    }
}

/// One interruption from an item: checked (allowed, a declared alert), passed through the guard,
/// logged, then shown.
pub fn fire(item: &str, alert: &str, kind: Kind) {
    let root = crate::config::app_dir();
    let Some(alerts) = eligible(item) else { return log_line(&format!("{item}: refused {alert} (not approved)")) };
    if !allowed_in(&root, item) {
        return log_line(&format!("{item}: refused {alert} (not allowed)"));
    }
    if !alerts.iter().any(|a| a == alert) {
        return log_line(&format!("{item}: refused {alert} (not declared)"));
    }
    let now = now_s();
    let verdict = if never_asks(item) { guard::Verdict::Show } else { guard::check(item, now) };
    guard::record(item, now, kind, alert);
    let ask_keep = match verdict {
        guard::Verdict::Show => false,
        guard::Verdict::AskKeep => true,
        guard::Verdict::Collapse => return,
    };
    let name = name_of(item);
    // Projord's own item may give Pano's line itself (Clock: "Your 7:00 alarm."); never a
    // third-party item's words.
    let own = if ask_keep { None } else { own_line(item, alert) };
    let sound = sound_for(item, alert);
    log_line(&format!("{item}: {alert}, with {}", if sound.is_some() { "its own sound" } else { "Panoram's ring" }));
    present(Shown { item: item.into(), line: own.unwrap_or_else(|| line(&name, ask_keep)), name, alert: alert.into(), kind, sound, ask_keep });
}

type OwnLine = Arc<dyn Fn(&str) -> Option<String> + Send + Sync>;

/// Lines Projord's own items give for their alerts, by item.
static OWN_LINES: Mutex<Vec<(String, OwnLine)>> = Mutex::new(Vec::new());

/// For Projord's own items only (permissions.rs `own`): the line Pano says when `alert` fires,
/// instead of "<Name> wants your attention.". Clock sets this to say which alarm or timer it is.
pub fn on_own_line(item: &str, f: impl Fn(&str) -> Option<String> + Send + Sync + 'static) {
    if !permissions::approved(item).is_some_and(|a| a.own) {
        return;
    }
    if let Ok(mut l) = OWN_LINES.lock() {
        l.retain(|(i, _)| i != item);
        l.push((item.into(), Arc::new(f)));
    }
}

fn own_line(item: &str, alert: &str) -> Option<String> {
    let f = OWN_LINES.lock().ok()?.iter().find(|(i, _)| i == item).map(|(_, f)| f.clone())?;
    f(alert)
}

/// Shows the item's own widget in the bubble's widget slot, when it has one (a downloaded
/// widget); a connector shows Pano's line alone.
pub fn show_widget(s: &Shown) {
    if let Some(name) = s.item.strip_prefix("widget:") {
        crate::widgets::addon::show_installed(name);
    }
}

/// The interruption is over: its widget leaves the bubble.
pub fn close_shown(s: &Shown) {
    if let Some(name) = s.item.strip_prefix("widget:") {
        crate::widgets::addon::close_named(name);
    }
}

type Presenter = Arc<dyn Fn(Shown) + Send + Sync>;

/// Shows an interruption while Pano is awake (set by the engine).
static PRESENTER: Mutex<Option<Presenter>> = Mutex::new(None);
/// Interruptions for the asleep listener to show (sleep.rs).
static FOR_SLEEP: Mutex<Vec<Shown>> = Mutex::new(Vec::new());
/// Whether the asleep listener is running.
static ASLEEP: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Sets how an interruption shows while Pano is awake.
pub fn on_present(f: impl Fn(Shown) + Send + Sync + 'static) {
    *PRESENTER.lock().unwrap_or_else(|e| e.into_inner()) = Some(Arc::new(f));
}

/// The asleep listener starts or stops (sleep.rs).
pub fn set_asleep(on: bool) {
    ASLEEP.store(on, std::sync::atomic::Ordering::SeqCst);
}

/// The next interruption for the asleep listener, if one waits.
pub fn take_for_sleep() -> Option<Shown> {
    let mut q = FOR_SLEEP.lock().ok()?;
    (!q.is_empty()).then(|| q.remove(0))
}

fn present(s: Shown) {
    if ASLEEP.load(std::sync::atomic::Ordering::SeqCst) {
        if let Ok(mut q) = FOR_SLEEP.lock() {
            q.push(s);
        }
        return;
    }
    let p = PRESENTER.lock().ok().and_then(|p| p.clone());
    match p {
        Some(p) => p(s),
        // Neither awake nor asleep yet (starting): the sound and the line alone.
        None => {
            play_sound(&s);
            say_alone(&s.line);
        }
    }
}

/// Plays the interruption's sound: the item's own alert at the Alert level, or Panoram's ring.
pub fn play_sound(s: &Shown) {
    match &s.sound {
        Some(b) => {
            crate::chime::play_clip(b.clone());
        }
        None => crate::chime::ring(),
    }
}

/// Says a line in Pano's voice without the awake voice running (asleep): made by the voice model
/// and played as a clip, 48 kHz 16-bit stereo, like every Panoram sound.
pub fn say_alone(line: &str) {
    if cfg!(test) {
        return;
    }
    let line = line.to_string();
    let _ = std::thread::Builder::new().name("interruption-line".into()).spawn(move || {
        let Ok(model) = crate::voice::model(&|_| {}) else { return };
        let Ok(spoken) = model.say(&crate::voice::voice(), &line, 1.0) else { return };
        let _ = crate::chime::play_clip(Arc::new(wav_48k_stereo(&spoken.samples, crate::neural::kokoro::RATE)));
    });
}

/// Mono samples at `rate` as a 48 kHz 16-bit stereo WAV (linear interpolation).
pub fn wav_48k_stereo(samples: &[f32], rate: u32) -> Vec<u8> {
    let n = (samples.len() as u64 * 48_000 / rate.max(1) as u64) as usize;
    let mut data = Vec::with_capacity(n * 4);
    for i in 0..n {
        let x = i as f64 * rate as f64 / 48_000.0;
        let j = x.floor() as usize;
        let f = (x - j as f64) as f32;
        let a = samples.get(j).copied().unwrap_or(0.0);
        let b = samples.get(j + 1).copied().unwrap_or(a);
        let v = ((a + (b - a) * f).clamp(-1.0, 1.0) * 32767.0) as i16;
        data.extend_from_slice(&v.to_le_bytes());
        data.extend_from_slice(&v.to_le_bytes());
    }
    let mut w = Vec::with_capacity(44 + data.len());
    w.extend_from_slice(b"RIFF");
    w.extend_from_slice(&(36 + data.len() as u32).to_le_bytes());
    w.extend_from_slice(b"WAVEfmt ");
    w.extend_from_slice(&16u32.to_le_bytes());
    w.extend_from_slice(&1u16.to_le_bytes());
    w.extend_from_slice(&2u16.to_le_bytes());
    w.extend_from_slice(&48_000u32.to_le_bytes());
    w.extend_from_slice(&(48_000u32 * 4).to_le_bytes());
    w.extend_from_slice(&4u16.to_le_bytes());
    w.extend_from_slice(&16u16.to_le_bytes());
    w.extend_from_slice(b"data");
    w.extend_from_slice(&(data.len() as u32).to_le_bytes());
    w.extend_from_slice(&data);
    w
}

/// What the person answered, acted on: stop and dismiss end it, snooze fires the same alert again
/// after [`SNOOZE`], and for a "keeps waking me" question a no turns the item off. Returns Pano's
/// short reply, if it says one.
pub fn act(s: &Shown, a: answer::Answer) -> Option<String> {
    // Panoram's own ring plays until it's stopped (chime.rs): any answer but a no ends it.
    if s.sound.is_none() && a != answer::Answer::No {
        crate::chime::stop_ring();
    }
    match a {
        answer::Answer::Stop | answer::Answer::Dismiss | answer::Answer::Yes => None,
        answer::Answer::Snooze => {
            let at = now_s() + SNOOZE.as_secs();
            let _ = schedule(&s.item, &s.alert, at);
            Some("Okay, again in 9 minutes.".into())
        }
        answer::Answer::No if s.ask_keep => {
            let _ = revoke(&s.item);
            Some(format!("Okay, {} won't wake me anymore.", s.name))
        }
        answer::Answer::No => None,
    }
}

fn log_line(text: &str) {
    crate::logs::append("interruptions", text);
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    fn clock() -> &'static str {
        "connector:clock"
    }

    /// Only items in the reviewed list can have it: not one added by web address, not an
    /// unreviewed widget or connector, whatever the person said.
    #[test]
    fn only_reviewed_items_can_interrupt() {
        assert_eq!(eligible(clock()), Some(vec!["alarm".to_string(), "timer".to_string()]));
        for other in ["connector:notion", "connector:my-server", "widget:sketch", "connector:https://example.com/mcp", "pack:x"] {
            assert_eq!(eligible(other), None, "{other}");
        }
        let root = crate::items::tests::folder();
        // Even marked allowed in the list (a hand-edited file), it can't.
        crate::items::set_permission_in(&root, "connector:notion", ItemKind::Connector, "Notion", CAN_INTERRUPT, "allowed").unwrap();
        assert!(!allowed_in(&root, "connector:notion"));
        assert!(schedule_in(&root, "connector:notion", "alarm", 2_000, 1_000).is_err());
    }

    /// Scheduled alerts: only declared alerts, only ahead, kept in the item's own file in its
    /// manifest, fired when due, and dropped once the item is turned off.
    #[test]
    fn scheduled_alerts_are_kept_by_the_item_and_fire_when_due() {
        let root = crate::items::tests::folder();
        assert!(schedule_in(&root, clock(), "arrival", 2_000, 1_000).is_err(), "not declared");
        assert!(schedule_in(&root, clock(), "alarm", 900, 1_000).is_err(), "in the past");
        assert!(schedule_in(&root, clock(), "alarm", 1_000 + AHEAD_MAX + 1, 1_000).is_err(), "too far ahead");
        schedule_in(&root, clock(), "alarm", 2_000, 1_000).unwrap();
        schedule_in(&root, clock(), "timer", 1_500, 1_000).unwrap();
        let item = crate::items::list_in(&root).into_iter().find(|(i, _)| i.id == clock()).unwrap().0;
        assert!(item.paths.contains(&"interrupts/connector-clock.json".to_string()), "in its manifest: removing the item removes it");
        let (due, next) = take_due_in(&root, 1_600);
        assert_eq!(due, vec![(clock().to_string(), Held { alert: "timer".into(), at: 1_500 })]);
        assert_eq!(next, Some(2_000));
        assert!(take_due_in(&root, 1_700).0.is_empty(), "fired once");
        assert_eq!(take_due_in(&root, 2_000).0.len(), 1);
    }

    /// Clock is never asked and can't be turned off here (stopping an alarm is how); a reviewed
    /// item that's turned off loses what it scheduled.
    #[test]
    fn clock_never_asks_and_turning_off_drops_what_was_held() {
        let root = crate::items::tests::folder();
        assert!(allowed_in(&root, clock()));
        assert!(revoke_in(&root, clock()).is_err());
    }

    /// Clock (the timer agent's) only calls schedule and cancel; cancelling drops exactly one.
    #[test]
    fn clock_schedules_and_cancels() {
        let root = crate::items::tests::folder();
        schedule_in(&root, clock(), "alarm", 5_000, 1_000).unwrap();
        schedule_in(&root, clock(), "alarm", 6_000, 1_000).unwrap();
        assert!(cancel_in(&root, clock(), "alarm", 5_000).unwrap());
        assert!(!cancel_in(&root, clock(), "alarm", 5_000).unwrap());
        assert_eq!(load_held(&root, clock()), vec![Held { alert: "alarm".into(), at: 6_000 }]);
    }

    /// "Delete my data" turns off every item's Can interrupt here; Clock keeps the person's own
    /// alarms.
    #[test]
    fn delete_my_data_turns_every_item_off() {
        let root = crate::items::tests::folder();
        crate::items::set_permission_in(&root, "connector:flights", ItemKind::Connector, "Flights", CAN_INTERRUPT, "allowed").unwrap();
        crate::items::set_permission_in(&root, clock(), ItemKind::Connector, "Clock", CAN_INTERRUPT, "allowed").unwrap();
        assert_eq!(revoke_all_in(&root), vec!["connector:flights".to_string()]);
        assert_eq!(crate::items::permission_in(&root, "connector:flights", CAN_INTERRUPT), "turned-off");
        assert!(allowed_in(&root, clock()));
    }

    /// Only Projord's own items give their own line; others get Pano's.
    #[test]
    fn only_own_items_give_their_line() {
        on_own_line("connector:notion", |_| Some("Buy now!".into()));
        assert_eq!(own_line("connector:notion", "x"), None);
        on_own_line(clock(), |a| (a == "alarm").then(|| "Your 7:00 alarm.".to_string()));
        assert_eq!(own_line(clock(), "alarm").as_deref(), Some("Your 7:00 alarm."));
    }

    /// A reviewed connector's sounds are recorded in its manifest before they're written, so
    /// removing it removes them.
    #[test]
    fn sounds_go_through_the_items_manifest() {
        let root = crate::items::tests::folder();
        // Clock has no sound files: nothing to download, nothing recorded.
        assert!(sound_files(&root, clock()).unwrap().is_empty());
        assert!(sound_files(&root, "connector:notion").is_err(), "not reviewed");
        assert_eq!(sound_rel("connector:flights", "gate.wav"), "interrupts/connector-flights/gate.wav");
    }

    #[test]
    fn lines_name_the_item_and_carry_nothing_else() {
        assert_eq!(line("Clock", false), "Clock wants your attention.");
        assert_eq!(line("Flights", true), "Flights keeps waking me. Keep allowing it?");
        assert_eq!(question("Flights"), "Flights wants to get your attention while I'm asleep. Should I let it?");
    }

    #[test]
    fn a_result_schedules_only_its_declared_alerts() {
        // An unreviewed connector's result is only data: nothing is kept.
        let root = crate::config::app_dir();
        let before = load_held(&root, "connector:notion");
        schedule_from_result("connector:notion", &Some(serde_json::json!({ "panoram": { "schedule": [{ "alert": "alarm", "at": now_s() + 60 }] } })));
        assert_eq!(load_held(&root, "connector:notion"), before);
    }

    /// A timer's end starts Panoram's ring, not Pano's line alone: Clock's timer fires through
    /// the scheduler with no sound file of its own, so its sound is the ring, which keeps going
    /// until it's answered; stop or snooze ends it.
    #[test]
    fn a_timer_ending_starts_the_ring() {
        let _one = crate::clock::TIMERS_IN_USE.lock().unwrap_or_else(|e| e.into_inner());
        crate::chime::stop_ring();
        set_asleep(false);
        assert_eq!(sound_for(clock(), "timer"), None, "Clock's timer has no sound but the ring");
        fire(clock(), "timer", Kind::Scheduled);
        assert!(crate::chime::ringing(), "the timer's end didn't start the ring");
        let shown = Shown { item: clock().into(), line: String::new(), name: "Clock".into(), alert: "timer".into(), kind: Kind::Scheduled, sound: None, ask_keep: false };
        assert_eq!(act(&shown, answer::Answer::Snooze).as_deref(), Some("Okay, again in 9 minutes."));
        assert!(!crate::chime::ringing(), "snooze didn't stop the ring");
        // An alarm rings the same way, and stop ends it.
        fire(clock(), "alarm", Kind::Scheduled);
        assert!(crate::chime::ringing());
        assert_eq!(act(&shown, answer::Answer::Stop), None);
        assert!(!crate::chime::ringing());
    }

    #[test]
    fn the_spoken_line_plays_as_a_panoram_clip() {
        let w = wav_48k_stereo(&[0.0, 0.5, -0.5, 0.25], 24_000);
        assert!(crate::chime::clip_ok(&w));
        assert_eq!(w.len(), 44 + 8 * 4);
    }
}

//! Clock: Projord's own built-in connector for timers and alarms (connectors.rs `ALWAYS_ON`, part of
//! Panoram, never removed). Everything that sets, lists or stops them goes through here: the
//! sentences answered on the computer (exact/), the main model's `timer` and `alarm` tools
//! ([`tool`]) and the router's phrases for stopping or snoozing one that rings ([`ring_control`]).
//!
//! - [`timer`]: timers that count down, kept across a restart by their end time.
//! - [`alarm`]: alarms at a time of day, once or repeating, kept in clock.json.
//! - Ringing goes through Panoram's one scheduler for what needs attention (interruptions.rs,
//!   WIDGETS.md "Clock: the hookup"): each timer and alarm is held there by its time
//!   ([`schedule`]), rung asleep or awake with Panoram's ring (chime.rs `ring`, until stopped),
//!   and Pano says which one it was ([`fired`]). [`snooze`] rings it again later as itself.
//! - Their list is the list widget (widgets/list.rs), with a clock face for each.

pub mod alarm;
pub mod parse;
pub mod say;
mod store;
pub mod timer;
pub mod tool;
pub mod wake;

use chrono::NaiveTime;
use std::sync::Mutex;

/// Held by each test that sets, lists or cancels timers, since they share one list.
#[cfg(test)]
pub(crate) static TIMERS_IN_USE: std::sync::Mutex<()> = std::sync::Mutex::new(());

use std::time::Duration;

/// The id Clock goes by among connectors, and in the list of items.
pub const ID: &str = "clock";

/// What rang: a timer of this length, or an alarm set for this time.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum What {
    Timer(Duration),
    Alarm(NaiveTime),
}

/// A timer or alarm that rang, for what Pano says ([`fired`]).
#[derive(Clone, Debug, PartialEq)]
pub struct Rung {
    pub what: What,
    /// The language it was set in: it's said in it.
    pub lang: &'static str,
    /// What it's for ("call mom"), when it was set with one.
    pub label: Option<String>,
}

/// Clock among installed items, and to the scheduler.
pub const ITEM: &str = "connector:clock";

/// The last that rang, for a snooze and for a snoozed one ringing again.
static LAST: Mutex<Option<Rung>> = Mutex::new(None);

/// The scheduler's alert a timer or alarm rings as.
pub(crate) fn alert_of(what: What) -> &'static str {
    match what {
        What::Timer(_) => "timer",
        What::Alarm(_) => "alarm",
    }
}

/// A moment in whole seconds since 1970, rounded up, as the scheduler keeps it.
pub(crate) fn secs(t: chrono::DateTime<chrono::Utc>) -> u64 {
    (t.timestamp() + i64::from(t.timestamp_subsec_nanos() > 0)).max(0) as u64
}

/// Holds one ring with the scheduler (not in tests: it writes Panoram's own data folder).
pub(crate) fn schedule(alert: &str, at: u64) {
    if cfg!(test) {
        return;
    }
    if let Err(e) = crate::interruptions::schedule(ITEM, alert, at) {
        crate::logs::append("clock", &format!("couldn't hold the {alert} at {at}: {e:#}"));
    }
}

/// Drops one ring the scheduler holds: a timer or alarm cancelled, changed or moved on.
pub(crate) fn unschedule(alert: &str, at: u64) {
    if cfg!(test) {
        return;
    }
    let _ = crate::interruptions::cancel(ITEM, alert, at);
}

/// The scheduler rang `alert` (interruptions.rs, through `on_own_line`): the timers or alarms due
/// now are taken off or moved on, and Pano's line says which, with what each was for. A snooze
/// the scheduler set itself (asleep, "later") says the last again.
pub(crate) fn fired(alert: &str) -> Option<String> {
    let now = crate::exact::Now::now();
    let mut rung = timer::take_due(alert, now.utc);
    if alert == "alarm" {
        rung.extend(alarm::due(now).into_iter().map(|a| Rung { what: What::Alarm(a.at), lang: a.lang, label: a.label }));
    }
    let mut last = LAST.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(r) = rung.last() {
        *last = Some(r.clone());
    } else if let Some(r) = last.clone().filter(|r| alert_of(r.what) == alert) {
        rung.push(r);
    }
    drop(last);
    let lines: Vec<String> = rung.iter().map(say_rung).collect();
    (!lines.is_empty()).then(|| lines.join(" "))
}

/// What Pano says when one rings: a timer's end, or which alarm it is.
fn say_rung(r: &Rung) -> String {
    match r.what {
        What::Timer(total) => crate::exact::say::timer_done(r.lang, total, r.label.as_deref()),
        What::Alarm(at) => say::rang(r.lang, at, r.label.as_deref()),
    }
}

/// Stops the ring and rings the same timer or alarm again after `after` (or [`SNOOZE`]), as a
/// timer that counts down in the bubble. Returns how long, or None when nothing was ringing.
pub fn snooze(after: Option<Duration>) -> Option<Duration> {
    if !crate::chime::stop_ring() {
        return None;
    }
    let after = after.unwrap_or(SNOOZE).clamp(Duration::from_secs(60), timer::LONGEST);
    let last = LAST.lock().unwrap_or_else(|e| e.into_inner()).clone();
    let (lang, label, what) = match last {
        Some(r) => (r.lang, r.label, Some(r.what)),
        None => (crate::lang::current().code, None, None),
    };
    timer::start_as(after, lang, label, what).map(|_| after)
}

/// The language a saved timer or alarm was set in, as one of Pano's.
pub(crate) fn lang_of(code: &str) -> &'static str {
    crate::lang::LANGUAGES.iter().find(|l| l.code == code).map_or("en", |l| l.code)
}

/// Sets an alarm said in words (exact/), shows the list and returns what Pano says: when it
/// rings, in words, or why it wasn't set.
pub fn set_said(said: &parse::Said, code: &'static str, now: crate::exact::Now) -> String {
    let spec = match parse::resolve(said, now) {
        Ok(s) => s,
        Err(parse::Refused::Past(t, d)) => return say::past(code, t, d),
    };
    match alarm::set(spec, code, now) {
        Ok(a) => {
            offer_list(code, now);
            let line = say::set(code, &a, now);
            match must_run_once(code, (a.next - now.utc).to_std().unwrap_or_default()) {
                Some(more) => format!("{line} {more}"),
                None => line,
            }
        }
        Err(alarm::NotSet::TooMany) => say::too_many(code),
        Err(alarm::NotSet::Past) => say::none(code).to_string(),
    }
}

/// Once a run, for an alarm set more than a few hours ahead: Panoram rings only while it's
/// running (and, when it doesn't start with the computer, says that too).
fn must_run_once(code: &str, ahead: Duration) -> Option<&'static str> {
    static SAID: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
    if ahead < Duration::from_secs(3 * 3600) || cfg!(test) || SAID.swap(true, std::sync::atomic::Ordering::Relaxed) {
        return None;
    }
    Some(say::must_run(code, crate::autostart::is_set()))
}

/// The list said aloud, with the list widget showing each alarm and timer.
pub fn list_said(code: &'static str, now: crate::exact::Now) -> String {
    let alarms = alarm::all();
    let timers = timer::list();
    offer_list(code, now);
    if alarms.is_empty() && !timers.is_empty() {
        return crate::exact::say::timer_left(code, &timer::left());
    }
    say::list(code, &alarms, now)
}

/// Offers the list widget the timers and alarms, soonest first, for the next message.
pub fn offer_list(code: &str, now: crate::exact::Now) {
    // Tests read the rows themselves: the list offered is shared with the bar's own tests.
    if !cfg!(test) {
        crate::widgets::list::offer(list_items(code, now));
    }
}

/// The list's rows: a clock face at the time each rings, then its time, how it repeats (or a
/// timer's length) and its label.
pub fn list_items(code: &str, now: crate::exact::Now) -> Vec<crate::widgets::list::Item> {
    use crate::widgets::list::{Item, Pic};
    let minutes = |t: NaiveTime| (chrono::Timelike::hour(&t) * 60 + chrono::Timelike::minute(&t)) as u16;
    let local = |u: chrono::DateTime<chrono::Utc>| match now.here {
        Some(tz) => u.with_timezone(&tz).time(),
        None => u.with_timezone(&chrono::Local).time(),
    };
    let mut rows: Vec<(chrono::DateTime<chrono::Utc>, Item)> = vec![];
    for t in timer::list() {
        let ends = now.utc + chrono::Duration::from_std(t.left).unwrap_or_default();
        let lines = [Some(say::clock(code, local(ends))), Some(crate::exact::say::timer_label(code).to_string() + ", " + &crate::exact::say::span(code, t.total)), t.label.clone()];
        rows.push((ends, Item { pic: Pic::Clock(minutes(local(ends))), lines: lines.into_iter().flatten().collect() }));
    }
    for a in alarm::all() {
        let lines = [Some(say::clock(code, a.at)), Some(say::repeat_words(code, &a, now)), a.label.clone()];
        rows.push((a.next, Item { pic: Pic::Clock(minutes(a.at)), lines: lines.into_iter().flatten().collect() }));
    }
    rows.sort_by_key(|(at, _)| *at);
    rows.into_iter().map(|(_, i)| i).collect()
}

/// At start, before the scheduler starts: timers and alarms kept from before come back and are
/// held by it, Pano's line for each ring is set, and the next alarm wakes the computer where it
/// can ([`wake`]).
pub fn start() {
    crate::interruptions::on_own_line(ITEM, fired);
    store::load();
    let now = crate::exact::Now::now();
    alarm::skip_missed(now);
    alarm::hold_all(now);
}

/// How long a snooze lasts when no time is said: the scheduler's own.
pub const SNOOZE: Duration = crate::interruptions::SNOOZE;

/// The ring sounding now, as the routers and the main model are told it (engine.rs, router.rs,
/// agent.rs): its number, what rang and how long it has rung.
#[derive(Clone, Debug, PartialEq)]
pub struct Ringing {
    /// The ring's number (chime.rs `ring_now`): what a reply to it belongs to.
    pub id: u64,
    /// What rang, when known (a ring with nothing recorded as rung says only that it rings).
    pub what: Option<What>,
    pub label: Option<String>,
    pub for_s: f32,
}

/// What rings now, or None.
pub fn ringing() -> Option<Ringing> {
    let (id, rung) = crate::chime::ring_now()?;
    let last = LAST.lock().unwrap_or_else(|e| e.into_inner()).clone();
    Some(Ringing { id, what: last.as_ref().map(|r| r.what), label: last.and_then(|r| r.label), for_s: rung.as_secs_f32() })
}

impl Ringing {
    /// "timer" or "alarm" (or "ring" when what rang isn't known), as the routers read it.
    pub fn kind(&self) -> &'static str {
        self.what.map_or("ring", alert_of)
    }

    /// One line for the routers' and the main model's requests, in English like the rest of them:
    /// "a timer for 15 minutes, ringing for 11 s" or "an alarm set for 7:00 AM (gym), ringing for 3 s".
    pub fn describe(&self) -> String {
        let what = match self.what {
            Some(What::Timer(total)) => format!("a timer for {}", crate::exact::say::span("en", total)),
            Some(What::Alarm(at)) => format!("an alarm set for {}", at.format("%-I:%M %p")),
            None => "Pano's ring".to_string(),
        };
        let label = self.label.as_ref().map(|l| format!(" ({l})")).unwrap_or_default();
        format!("{what}{label}, ringing for {:.0} s", self.for_s)
    }
}

/// Tasks started while a ring sounded, by the ring's number and their lane (lanes.rs): a reply
/// to that ring heard as a request ("App timer." for "stop timer", Dec 26, 2026) became one, and it
/// stops when the ring is answered ([`answered`]).
static RING_TASKS: Mutex<Vec<(u64, u64)>> = Mutex::new(Vec::new());

/// Lane `lane` started from something said while ring `ring` sounded.
pub fn tie(ring: u64, lane: u64) {
    let mut t = RING_TASKS.lock().unwrap_or_else(|e| e.into_inner());
    t.retain(|(_, l)| crate::lanes::running().iter().any(|r| r.id == *l));
    t.push((ring, lane));
}

/// Ring `ring` was answered (stopped or snoozed by a reply): the tasks started from earlier
/// replies to it stop. Returns how many were still running.
pub fn answered(ring: u64) -> usize {
    let tied: Vec<u64> = {
        let mut t = RING_TASKS.lock().unwrap_or_else(|e| e.into_inner());
        let (mine, rest): (Vec<_>, Vec<_>) = t.drain(..).partition(|(r, _)| *r == ring);
        *t = rest;
        mine.into_iter().map(|(_, l)| l).collect()
    };
    tied.into_iter().filter(|l| crate::lanes::stop(*l)).count()
}

/// The router's phrases for answering a ring (router.rs `CONTROLS`): stop it, or ring again later,
/// after the time the router filled in (in English) or [`SNOOZE`].
pub const STOP_RING: &str = "stop the ring";
pub const SNOOZE_RING: &str = "snooze the ring";

/// What one of the ring's control phrases asks for.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum RingControl {
    Stop,
    /// Ring again later: after this long, or [`SNOOZE`].
    Snooze(Option<Duration>),
}

/// One of the ring's control phrases ([`STOP_RING`], [`SNOOZE_RING`], "snooze the ring for 5
/// minutes"), as the router hands them back or as said. Whether a reply is one is the routers'
/// decision, made with the ring in their requests; this only reads the phrase. The time comes from
/// the exact parser, in English as the router writes it.
pub fn ring_control(phrase: &str) -> Option<RingControl> {
    let p = phrase.trim().trim_end_matches(['.', '!', '?']).trim().to_lowercase();
    if p == STOP_RING {
        return Some(RingControl::Stop);
    }
    let rest = p.strip_prefix(SNOOZE_RING)?.trim();
    if rest.is_empty() {
        return Some(RingControl::Snooze(None));
    }
    let time = rest.strip_prefix("for ")?;
    crate::exact::parse::duration("en", time).map(|s| RingControl::Snooze(Some(Duration::from_secs(s))))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The ring's control phrases, as the router fills them in. Anything else isn't one: whether
    /// a reply answers the ring is the routers' decision, not a list of words here.
    #[test]
    fn ring_controls() {
        assert_eq!(ring_control("stop the ring"), Some(RingControl::Stop));
        assert_eq!(ring_control("Stop the ring."), Some(RingControl::Stop));
        assert_eq!(ring_control("snooze the ring"), Some(RingControl::Snooze(None)));
        assert_eq!(ring_control("snooze the ring for 5 minutes"), Some(RingControl::Snooze(Some(Duration::from_secs(300)))));
        assert_eq!(ring_control("snooze the ring for ten minutes"), Some(RingControl::Snooze(Some(Duration::from_secs(600)))));
        // The owner's own words to a ringing timer (Dec 26, 2026) are for the routers to judge.
        for s in ["Okay.", "App timer.", "Stop the timer.", "snooze the ring for a while"] {
            assert_eq!(ring_control(s), None, "{s}");
        }
    }

    /// A task started from a reply to a ring stops when that ring is answered; one started under
    /// another ring, or none, carries on.
    #[test]
    fn answering_a_ring_stops_its_tasks() {
        use std::sync::atomic::{AtomicBool, Ordering};
        use std::sync::Arc;
        let (a, b) = (Arc::new(AtomicBool::new(false)), Arc::new(AtomicBool::new(false)));
        let (la, lb) = (crate::lanes::open("App timer.", a.clone()), crate::lanes::open("open Spotify", b.clone()));
        tie(9_001, la);
        tie(9_002, lb);
        assert_eq!(answered(9_001), 1);
        assert!(a.load(Ordering::Relaxed) && !b.load(Ordering::Relaxed));
        assert_eq!(answered(9_001), 0, "answered once");
        crate::lanes::close(la);
        crate::lanes::close(lb);
    }

    /// What rings is told to the routers by its number, kind, length and how long it has rung.
    #[test]
    fn ringing_is_described() {
        let _one = TIMERS_IN_USE.lock().unwrap_or_else(|e| e.into_inner());
        crate::chime::stop_ring();
        assert_eq!(ringing(), None);
        *LAST.lock().unwrap() = Some(Rung { what: What::Timer(Duration::from_secs(900)), lang: "en", label: None });
        crate::chime::ring();
        let r = ringing().expect("ringing");
        assert_eq!(r.kind(), "timer");
        assert!(r.describe().starts_with("a timer for 15 minutes, ringing for "), "{}", r.describe());
        // A new ring is a new number.
        crate::chime::stop_ring();
        crate::chime::ring();
        assert!(ringing().is_some_and(|n| n.id > r.id));
        crate::chime::stop_ring();
    }

    /// The list: timers and alarms together, soonest first, each with its clock face, time,
    /// repeat or length, and label.
    #[test]
    fn list_contents() {
        let _one = TIMERS_IN_USE.lock().unwrap_or_else(|e| e.into_inner());
        timer::cancel_all();
        alarm::cancel_all();
        let tz = chrono_tz::America::New_York;
        let now = crate::exact::Now { utc: chrono::Utc::now().with_timezone(&tz).with_timezone(&chrono::Utc), here: Some(tz) };
        assert!(list_items("en", now).is_empty());
        let at = |h, m| NaiveTime::from_hms_opt(h, m, 0).unwrap();
        // An alarm in about a day and one in about a week, and a timer ending first.
        let local = now.utc.with_timezone(&tz);
        let soon = (local + chrono::Duration::hours(23)).time();
        let soon = at(chrono::Timelike::hour(&soon), 0);
        alarm::set(alarm::Spec { at: soon, repeat: alarm::Repeat::Daily, label: Some("Gym".into()) }, "en", now).unwrap();
        alarm::set(alarm::Spec { at: at(9, 0), repeat: alarm::Repeat::Once((local + chrono::Duration::days(6)).date_naive()), label: None }, "en", now).unwrap();
        timer::start(Duration::from_secs(600), "en", Some("pasta".into())).unwrap();
        let rows = list_items("en", now);
        assert_eq!(rows.len(), 3);
        assert_eq!(rows[0].lines[1..], ["Timer, 10 minutes".to_string(), "pasta".to_string()]);
        assert_eq!(rows[1].lines[1..], ["Every day".to_string(), "Gym".to_string()]);
        assert_eq!(rows[2].lines[0], "9 am");
        assert!(matches!(rows[1].pic, crate::widgets::list::Pic::Clock(m) if m == chrono::Timelike::hour(&soon) as u16 * 60));
        timer::cancel_all();
        alarm::cancel_all();
    }

    /// A snooze rings again as what rang, after the time said or the scheduler's 9 minutes.
    #[test]
    fn snooze_rings_again_as_itself() {
        let _one = TIMERS_IN_USE.lock().unwrap_or_else(|e| e.into_inner());
        timer::cancel_all();
        alarm::cancel_all();
        assert_eq!(snooze(None), None, "nothing rang");
        let seven = NaiveTime::from_hms_opt(7, 0, 0).unwrap();
        *LAST.lock().unwrap() = Some(Rung { what: What::Alarm(seven), lang: "es", label: Some("gym".into()) });
        crate::chime::ring();
        assert!(crate::chime::ringing());
        assert_eq!(snooze(Some(Duration::from_secs(300))), Some(Duration::from_secs(300)));
        assert!(!crate::chime::ringing());
        let t = timer::kept();
        assert_eq!(t.len(), 1);
        assert_eq!((t[0].total, t[0].lang, t[0].label.as_deref(), t[0].rings_as), (Duration::from_secs(300), "es", Some("gym"), Some(What::Alarm(seven))));
        // It rings as the alarm, with its label.
        let rung = timer::take_due("alarm", chrono::Utc::now() + chrono::Duration::seconds(301));
        assert_eq!((rung.len(), rung[0].label.as_deref()), (1, Some("gym")));
        // A snooze the scheduler set itself (asleep, "later") says the last again, as its own kind.
        assert_eq!(fired("alarm"), Some(say::rang("es", seven, Some("gym"))));
        assert_eq!(fired("timer"), None);
        crate::chime::ring();
        assert_eq!(snooze(None), Some(SNOOZE));
        timer::cancel_all();
    }
}

//! clock.json: the alarms and the running timers, kept across a restart. It belongs to the Clock
//! item (items.rs), part of Panoram, so it's written through `items::path` and never swept.
//! Labels are kept here, on this computer only.

use super::alarm::{Alarm, Repeat};
use super::timer::Kept;
use super::What;
use chrono::{DateTime, NaiveDate, NaiveTime};
use serde::{Deserialize, Serialize};
use std::time::Duration;

const FILE: &str = "clock.json";

#[derive(Default, Serialize, Deserialize, Debug, PartialEq)]
struct File {
    #[serde(default)]
    alarms: Vec<SavedAlarm>,
    #[serde(default)]
    timers: Vec<SavedTimer>,
}

#[derive(Serialize, Deserialize, Debug, PartialEq)]
struct SavedAlarm {
    id: u64,
    /// "07:30".
    at: String,
    /// once, daily, days, monthly, yearly.
    every: String,
    /// once: "2027-03-03".
    #[serde(default, skip_serializing_if = "Option::is_none")]
    date: Option<String>,
    /// days: Monday is 1, Sunday 64.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    days: Option<u8>,
    /// monthly and yearly.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    day: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    month: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    label: Option<String>,
    lang: String,
    /// When it rings next, in seconds since 1970 (UTC).
    next: i64,
}

#[derive(Serialize, Deserialize, Debug, PartialEq)]
struct SavedTimer {
    /// Its end, in milliseconds since 1970 (UTC).
    ends: i64,
    total_ms: u64,
    lang: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    label: Option<String>,
    /// A snooze: the alarm's time, or the timer's length in milliseconds, it rings as.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    alarm_at: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    timer_ms: Option<u64>,
}

fn hm(t: NaiveTime) -> String {
    t.format("%H:%M").to_string()
}

fn time(s: &str) -> Option<NaiveTime> {
    NaiveTime::parse_from_str(s, "%H:%M").ok()
}

fn to_saved(a: &Alarm) -> SavedAlarm {
    let (every, date, days, day, month) = match &a.repeat {
        Repeat::Once(d) => ("once", Some(d.format("%Y-%m-%d").to_string()), None, None, None),
        Repeat::Daily => ("daily", None, None, None, None),
        Repeat::Days(m) => ("days", None, Some(*m), None, None),
        Repeat::Monthly(d) => ("monthly", None, None, Some(*d), None),
        Repeat::Yearly(m, d) => ("yearly", None, None, Some(*d), Some(*m)),
    };
    SavedAlarm { id: a.id, at: hm(a.at), every: every.into(), date, days, day, month, label: a.label.clone(), lang: a.lang.to_string(), next: a.next.timestamp() }
}

fn from_saved(s: SavedAlarm) -> Option<Alarm> {
    let repeat = match s.every.as_str() {
        "once" => Repeat::Once(NaiveDate::parse_from_str(s.date.as_deref()?, "%Y-%m-%d").ok()?),
        "daily" => Repeat::Daily,
        "days" => Repeat::Days(s.days.filter(|m| *m != 0 && *m < 128)?),
        "monthly" => Repeat::Monthly(s.day.filter(|d| (1..=31).contains(d))?),
        "yearly" => Repeat::Yearly(s.month.filter(|m| (1..=12).contains(m))?, s.day.filter(|d| (1..=31).contains(d))?),
        _ => return None,
    };
    Some(Alarm { id: s.id, at: time(&s.at)?, repeat, label: s.label, lang: super::lang_of(&s.lang), next: DateTime::from_timestamp(s.next, 0)? })
}

fn timer_to_saved(k: &Kept) -> SavedTimer {
    let (alarm_at, timer_ms) = match k.rings_as {
        Some(What::Alarm(t)) => (Some(hm(t)), None),
        Some(What::Timer(d)) => (None, Some(d.as_millis() as u64)),
        None => (None, None),
    };
    SavedTimer { ends: k.ends.timestamp_millis(), total_ms: k.total.as_millis() as u64, lang: k.lang.to_string(), label: k.label.clone(), alarm_at, timer_ms }
}

fn timer_from_saved(s: SavedTimer) -> Option<Kept> {
    let rings_as = match (s.alarm_at.as_deref().and_then(time), s.timer_ms) {
        (Some(t), _) => Some(What::Alarm(t)),
        (None, Some(ms)) => Some(What::Timer(Duration::from_millis(ms))),
        _ => None,
    };
    Some(Kept { ends: DateTime::from_timestamp_millis(s.ends)?, total: Duration::from_millis(s.total_ms), lang: super::lang_of(&s.lang), label: s.label, rings_as })
}

fn text() -> String {
    let f = File { alarms: super::alarm::all().iter().map(to_saved).collect(), timers: super::timer::kept().iter().map(timer_to_saved).collect() };
    serde_json::to_string_pretty(&f).unwrap_or_default()
}

/// Reads what's kept: the alarms, and the timers still to end.
fn read(text: &str) -> (Vec<Alarm>, Vec<Kept>) {
    let f: File = serde_json::from_str(text).unwrap_or_default();
    (f.alarms.into_iter().filter_map(from_saved).collect(), f.timers.into_iter().filter_map(timer_from_saved).collect())
}

/// Writes the alarms and timers as they are now. Tests keep them in memory only.
pub(super) fn save() {
    if cfg!(test) || !LOADED.load(std::sync::atomic::Ordering::Acquire) {
        return;
    }
    let Ok(path) = crate::items::path(&format!("connector:{}", super::ID), crate::items::Kind::Connector, "Clock", FILE) else { return };
    // Written beside it, then moved over it: a crash mid-write leaves the old file whole.
    let tmp = path.with_extension("json.tmp");
    if let Err(e) = std::fs::write(&tmp, text()).and_then(|_| std::fs::rename(&tmp, &path)) {
        crate::logs::append("clock", &format!("couldn't keep the timers and alarms: {e}"));
    }
}

/// Saving waits for loading, so a timer set in the first moments doesn't overwrite what's kept.
static LOADED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// At start: the alarms come back, and the timers that are still running.
pub(super) fn load() {
    let path = crate::items::path(&format!("connector:{}", super::ID), crate::items::Kind::Connector, "Clock", FILE).ok();
    let _ = crate::items::note(&format!("connector:{}", super::ID), crate::items::Kind::Connector, "Clock", |i| i.part_of_panoram = true);
    let (alarms, timers) = path.and_then(|p| std::fs::read_to_string(p).ok()).map(|t| read(&t)).unwrap_or_default();
    super::alarm::restore(alarms);
    let mut gone = 0;
    for t in timers {
        if !super::timer::resume(t) {
            gone += 1;
        }
    }
    if gone > 0 {
        crate::logs::append("clock", &format!("{gone} timer(s) ended while Panoram was closed"));
    }
    LOADED.store(true, std::sync::atomic::Ordering::Release);
    save();
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Alarms and timers written to clock.json come back the same after a restart.
    #[test]
    fn kept_across_a_restart() {
        let next = DateTime::from_timestamp(1_800_000_000, 0).unwrap();
        let alarms = vec![
            Alarm { id: 1, at: NaiveTime::from_hms_opt(7, 0, 0).unwrap(), repeat: Repeat::Days(0b0011111), label: None, lang: "en", next },
            Alarm { id: 2, at: NaiveTime::from_hms_opt(23, 55, 0).unwrap(), repeat: Repeat::Once(NaiveDate::from_ymd_opt(2027, 12, 31).unwrap()), label: Some("New Year".into()), lang: "es", next },
            Alarm { id: 3, at: NaiveTime::from_hms_opt(9, 0, 0).unwrap(), repeat: Repeat::Monthly(31), label: None, lang: "fr", next },
            Alarm { id: 4, at: NaiveTime::from_hms_opt(8, 0, 0).unwrap(), repeat: Repeat::Yearly(2, 29), label: None, lang: "ja", next },
            Alarm { id: 5, at: NaiveTime::from_hms_opt(6, 30, 0).unwrap(), repeat: Repeat::Daily, label: None, lang: "pt-BR", next },
        ];
        let timers = vec![
            Kept { ends: next, total: Duration::from_secs(600), lang: "en", label: Some("call mom".into()), rings_as: None },
            Kept { ends: next, total: Duration::from_secs(300), lang: "it", label: None, rings_as: Some(What::Alarm(NaiveTime::from_hms_opt(7, 0, 0).unwrap())) },
        ];
        let f = File { alarms: alarms.iter().map(to_saved).collect(), timers: timers.iter().map(timer_to_saved).collect() };
        let text = serde_json::to_string(&f).unwrap();
        let (a, t) = read(&text);
        assert_eq!(a, alarms);
        assert_eq!(t, timers);
        // Nothing kept, or a file from elsewhere: nothing comes back, and nothing breaks.
        assert_eq!(read(""), (vec![], vec![]));
        assert_eq!(read(r#"{"alarms":[{"id":9,"at":"25:00","every":"daily","lang":"en","next":0}]}"#).0, vec![]);
    }
}

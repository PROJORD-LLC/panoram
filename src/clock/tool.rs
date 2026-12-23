//! Clock's tools for the main model, direct ones for speed (Clock is listed among the connectors
//! with none, so there's one way to call them):
//!
//! - `timer`: the timers of [`super::timer`] (the same ones set by voice, with the same limits),
//!   set with an optional label ("remind me in 10 minutes to call mom"), the time left, the list,
//!   cancelling one or all, and stopping or snoozing a ring.
//! - `alarm`: the alarms of [`super::alarm`]: set at a time, once on a date or repeating, the
//!   list, deleting one or all, and stopping or snoozing a ring.
//!
//! When one rings it rings until it's stopped, and Pano says it with its label (engine.rs).

use super::alarm::{self, Repeat, Spec};
use super::timer;
use crate::exact::{say, Now};
use chrono::{NaiveDate, NaiveTime, Weekday};
use serde_json::{json, Value};
use std::time::Duration;

/// The timer tool's name. Its description is the open model's (descriptions.rs), [`UNWRITTEN`]
/// until then.
pub const TOOL: &str = "timer";
pub const ALARM: &str = "alarm";

/// Until the open model's descriptions are approved (projord-ai `python -m describe timer` and
/// `alarm`, kept in descriptions/), the tools go with this mark: descriptions steer the model, so
/// they aren't written here.
pub const UNWRITTEN: &str = "(description not written yet)";

/// The timer tool's inputs, kept to names, types and limits: words describing them steer the model.
pub fn schema() -> Value {
    json!({
        "type": "object",
        "properties": {
            "action": { "type": "string", "enum": ["set", "left", "list", "cancel", "stop", "snooze"] },
            "seconds": { "type": "integer", "minimum": 1, "maximum": timer::LONGEST.as_secs() },
            "label": { "type": "string" },
            "id": { "type": "integer" }
        },
        "required": ["action"]
    })
}

/// Carries out a call. Ok is the result for the model; Err an error to send back as one.
pub fn run(input: &Value) -> Result<String, String> {
    match input.get("action").and_then(Value::as_str).unwrap_or("") {
        "set" => set(input),
        "left" | "list" => Ok(listed()),
        "cancel" => Ok(cancel(input.get("id").and_then(Value::as_u64))),
        "stop" => Ok(stop()),
        "snooze" => Ok(snooze(input)),
        other => Err(format!("Unknown action \"{other}\": set, left, list, cancel, stop or snooze.")),
    }
}

fn stop() -> String {
    if crate::chime::stop_ring() { "The ring stopped.".into() } else { "Nothing is ringing.".into() }
}

/// Snoozes a ring: `seconds`, or `minutes`, or 9 minutes (the scheduler's snooze).
fn snooze(input: &Value) -> String {
    let after = input.get("seconds").and_then(Value::as_u64).or_else(|| input.get("minutes").and_then(Value::as_u64).map(|m| m * 60)).filter(|s| *s > 0).map(Duration::from_secs);
    match super::snooze(after) {
        Some(d) => format!("Snoozed: it rings again in {}.", say::span("en", d)),
        None => "Nothing is ringing.".into(),
    }
}

/// The alarm tool's inputs: names, types and limits only.
pub fn alarm_schema() -> Value {
    json!({
        "type": "object",
        "properties": {
            "action": { "type": "string", "enum": ["set", "list", "cancel", "stop", "snooze"] },
            "time": { "type": "string", "pattern": "^[0-2]?[0-9]:[0-5][0-9]$" },
            "repeat": { "type": "string", "enum": ["once", "daily", "weekdays", "weekends", "days", "monthly", "yearly"] },
            "date": { "type": "string", "format": "date" },
            "days": { "type": "array", "items": { "type": "string", "enum": ["monday", "tuesday", "wednesday", "thursday", "friday", "saturday", "sunday"] } },
            "day": { "type": "integer", "minimum": 1, "maximum": 31 },
            "month": { "type": "integer", "minimum": 1, "maximum": 12 },
            "label": { "type": "string" },
            "id": { "type": "integer" },
            "minutes": { "type": "integer", "minimum": 1, "maximum": 1440 }
        },
        "required": ["action"]
    })
}

/// Carries out an alarm call at `now`. Ok is the result for the model; Err an error to send back.
pub fn run_alarm(input: &Value, now: Now) -> Result<String, String> {
    match input.get("action").and_then(Value::as_str).unwrap_or("") {
        "set" => set_alarm(input, now),
        "list" => Ok(alarms_listed(now)),
        "cancel" => Ok(match input.get("id").and_then(Value::as_u64) {
            Some(id) if alarm::cancel(id) => format!("Alarm {id} deleted."),
            Some(id) => format!("No alarm {id}."),
            None => match alarm::cancel_all() {
                0 => "No alarms set.".into(),
                1 => "1 alarm deleted.".into(),
                n => format!("{n} alarms deleted."),
            },
        }),
        "stop" => Ok(stop()),
        "snooze" => Ok(snooze(input)),
        other => Err(format!("Unknown action \"{other}\": set, list, cancel, stop or snooze.")),
    }
}

fn set_alarm(input: &Value, now: Now) -> Result<String, String> {
    let at = input.get("time").and_then(Value::as_str).and_then(|t| NaiveTime::parse_from_str(t.trim(), "%H:%M").ok()).ok_or("set needs time, as HH:MM in 24 hours.")?;
    let date = input.get("date").and_then(Value::as_str).map(|d| NaiveDate::parse_from_str(d.trim(), "%Y-%m-%d").map_err(|_| "date is YYYY-MM-DD.".to_string())).transpose()?;
    let num = |k: &str| input.get(k).and_then(Value::as_u64).map(|v| v as u32);
    let repeat = match input.get("repeat").and_then(Value::as_str).unwrap_or("once") {
        "once" => Repeat::Once(match date {
            Some(d) => d,
            // No date: the next time it comes, today or tomorrow.
            None => {
                let today = now.local().date();
                if today.and_time(at) > now.local() { today } else { today + chrono::Duration::days(1) }
            }
        }),
        "daily" => Repeat::Daily,
        "weekdays" => Repeat::Days(alarm::WEEKDAYS),
        "weekends" => Repeat::Days(alarm::WEEKENDS),
        "days" => {
            let mut mask = 0u8;
            for d in input.get("days").and_then(Value::as_array).into_iter().flatten().filter_map(Value::as_str) {
                mask |= alarm::day_bit(d.parse::<Weekday>().map_err(|_| format!("\"{d}\" isn't a day of the week."))?);
            }
            if mask == 0 {
                return Err("repeat \"days\" needs days.".into());
            }
            Repeat::Days(mask)
        }
        "monthly" => Repeat::Monthly(num("day").or(date.map(|d| chrono::Datelike::day(&d))).filter(|d| (1..=31).contains(d)).ok_or("monthly needs day (1-31) or date.")?),
        "yearly" => match (num("month"), num("day"), date) {
            (Some(m), Some(d), _) if (1..=12).contains(&m) && (1..=31).contains(&d) => Repeat::Yearly(m, d),
            (_, _, Some(x)) => Repeat::Yearly(chrono::Datelike::month(&x), chrono::Datelike::day(&x)),
            _ => return Err("yearly needs month and day, or date.".into()),
        },
        other => return Err(format!("Unknown repeat \"{other}\".")),
    };
    let label = input.get("label").and_then(Value::as_str).map(str::to_string);
    match alarm::set(Spec { at, repeat, label }, crate::lang::current().code, now) {
        Ok(a) => {
            super::offer_list("en", now);
            Ok(format!("Alarm {} set: {}{}. It rings next at {}.", a.id, super::say::when("en", &a, now), labelled(&a.label), local(now, a.next)))
        }
        Err(alarm::NotSet::Past) => Ok("Not set: that date and time have passed.".into()),
        Err(alarm::NotSet::TooMany) => Ok(format!("Not set: {} alarms are already set, the most there can be.", alarm::MOST)),
    }
}

fn local(now: Now, t: chrono::DateTime<chrono::Utc>) -> String {
    let f = "%A, %B %-d, %Y, %-I:%M %p";
    match now.here {
        Some(tz) => t.with_timezone(&tz).format(f).to_string(),
        None => t.with_timezone(&chrono::Local).format(f).to_string(),
    }
}

fn alarms_listed(now: Now) -> String {
    let all = alarm::all();
    let ring = crate::chime::ringing().then(|| "Something is ringing now.".to_string());
    super::offer_list("en", now);
    if all.is_empty() {
        return ring.unwrap_or_else(|| "No alarms set.".into());
    }
    ring.into_iter()
        .chain(all.iter().map(|a| format!("Alarm {}: {}{}; next {}.", a.id, super::say::when("en", a, now), labelled(&a.label), local(now, a.next))))
        .collect::<Vec<_>>()
        .join("\n")
}

fn set(input: &Value) -> Result<String, String> {
    let secs = input.get("seconds").and_then(Value::as_u64).filter(|s| *s > 0).ok_or("set needs seconds, a whole number above 0.")?;
    let total = Duration::from_secs(secs);
    if total > timer::LONGEST {
        return Ok(format!("Not set: a timer lasts at most {}.", say::span("en", timer::LONGEST)));
    }
    if timer::count() >= timer::MOST {
        return Ok(format!("Not set: {} timers already run, the most at once.", timer::MOST));
    }
    let label = input.get("label").and_then(Value::as_str).map(str::trim).filter(|l| !l.is_empty()).map(str::to_string);
    let Some(id) = timer::start(total, crate::lang::current().code, label.clone()) else {
        return Ok("Not set: the timer couldn't start.".into());
    };
    let ends = chrono::Local::now() + chrono::Duration::seconds(secs as i64);
    Ok(format!("Timer {id} set for {}{}, ending at {}.", say::span("en", total), labelled(&label), ends.format("%-I:%M:%S %p")))
}

fn labelled(label: &Option<String>) -> String {
    label.as_ref().map(|l| format!(", label \"{l}\"")).unwrap_or_default()
}

fn listed() -> String {
    let all = timer::list();
    let ring = crate::chime::ringing().then(|| "Something is ringing now.".to_string());
    if all.is_empty() {
        return ring.unwrap_or_else(|| "No timers running.".into());
    }
    ring.into_iter()
        .chain(all.iter()
        .map(|t| format!("Timer {}: {} left of {}{}.", t.id, say::span("en", round_up(t.left)), say::span("en", t.total), labelled(&t.label))))
        .collect::<Vec<_>>()
        .join("\n")
}

fn cancel(id: Option<u64>) -> String {
    // A ringing timer is cancelled by stopping its ring.
    if crate::chime::stop_ring() && id.is_none() && timer::count() == 0 {
        return "The ring stopped.".into();
    }
    match id {
        Some(id) if timer::cancel(id) => format!("Timer {id} cancelled."),
        Some(id) => format!("No timer {id} running."),
        None => match timer::cancel_all() {
            0 => "No timers running.".into(),
            1 => "1 timer cancelled.".into(),
            n => format!("{n} timers cancelled."),
        },
    }
}

/// To the whole second, up: "1 second left" until it rings.
fn round_up(d: Duration) -> Duration {
    Duration::from_secs(d.as_secs() + u64::from(d.subsec_nanos() > 0))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The whole tool on the shared timers: one test, since timers are shared by the process.
    #[test]
    fn set_list_and_cancel() {
        let _one = crate::clock::TIMERS_IN_USE.lock().unwrap_or_else(|e| e.into_inner());
        timer::cancel_all();
        assert!(run(&json!({ "action": "set" })).is_err());
        assert!(run(&json!({ "action": "wait" })).is_err());
        let out = run(&json!({ "action": "set", "seconds": 600, "label": " call mom " })).unwrap();
        assert!(out.starts_with("Timer ") && out.contains("set for 10 minutes, label \"call mom\", ending at "), "{out}");
        assert_eq!(timer::sign().unwrap().label.as_deref(), Some("call mom"));
        assert!(run(&json!({ "action": "set", "seconds": 90_000 })).unwrap().starts_with("Not set: a timer lasts at most 24 hours"));
        let list = run(&json!({ "action": "list" })).unwrap();
        assert!(list.contains(" left of 10 minutes, label \"call mom\"."), "{list}");
        let id = timer::list()[0].id;
        assert_eq!(run(&json!({ "action": "cancel", "id": id + 1000 })).unwrap(), format!("No timer {} running.", id + 1000));
        assert_eq!(run(&json!({ "action": "cancel", "id": id })).unwrap(), format!("Timer {id} cancelled."));
        assert_eq!(run(&json!({ "action": "left" })).unwrap(), "No timers running.");
        for _ in 0..timer::MOST {
            run(&json!({ "action": "set", "seconds": 60 })).unwrap();
        }
        assert_eq!(run(&json!({ "action": "set", "seconds": 60 })).unwrap(), "Not set: 10 timers already run, the most at once.");
        assert_eq!(run(&json!({ "action": "cancel" })).unwrap(), "10 timers cancelled.");
        // A ring: shown in the list, stopped by stop or cancel.
        crate::chime::ring();
        assert_eq!(run(&json!({ "action": "list" })).unwrap(), "Something is ringing now.");
        assert_eq!(run(&json!({ "action": "stop" })).unwrap(), "The ring stopped.");
        assert_eq!(run(&json!({ "action": "stop" })).unwrap(), "Nothing is ringing.");
        crate::chime::ring();
        assert_eq!(run(&json!({ "action": "cancel" })).unwrap(), "The ring stopped.");
        assert!(!crate::chime::ringing());
    }

    /// The alarm tool: set once, repeating and on a date, listed, refused in the past, deleted.
    #[test]
    fn alarm_tool() {
        use chrono::TimeZone;
        let _one = crate::clock::TIMERS_IN_USE.lock().unwrap_or_else(|e| e.into_inner());
        alarm::cancel_all();
        let tz = chrono_tz::America::New_York;
        let now = Now { utc: tz.with_ymd_and_hms(2026, 12, 23, 10, 0, 0).unwrap().with_timezone(&chrono::Utc), here: Some(tz) };
        let r = |v: Value| run_alarm(&v, now);
        assert!(r(json!({ "action": "set" })).is_err());
        assert_eq!(r(json!({ "action": "set", "time": "07:00" })).unwrap(), "Alarm 1 set: 7 am tomorrow. It rings next at Thursday, December 24, 2026, 7:00 AM.");
        assert_eq!(r(json!({ "action": "set", "time": "07:00", "repeat": "weekdays", "label": "gym" })).unwrap(), "Alarm 2 set: 7 am every weekday, label \"gym\". It rings next at Thursday, December 24, 2026, 7:00 AM.");
        assert_eq!(r(json!({ "action": "set", "time": "09:00", "date": "2027-03-03" })).unwrap(), "Alarm 3 set: 9 am on Wednesday, March 3. It rings next at Wednesday, March 3, 2027, 9:00 AM.");
        assert_eq!(r(json!({ "action": "set", "time": "09:00", "date": "2026-12-01" })).unwrap(), "Not set: that date and time have passed.");
        assert!(r(json!({ "action": "set", "time": "09:00", "repeat": "days", "days": ["funday"] })).is_err());
        assert!(r(json!({ "action": "set", "time": "08:00", "repeat": "yearly", "month": 2, "day": 29 })).unwrap().starts_with("Alarm 4 set: 8 am every year on February 29."));
        let list = r(json!({ "action": "list" })).unwrap();
        assert_eq!(list.lines().count(), 4, "{list}");
        assert!(list.starts_with("Alarm 1: 7 am tomorrow; next Thursday"), "{list}");
        assert_eq!(r(json!({ "action": "cancel", "id": 3 })).unwrap(), "Alarm 3 deleted.");
        assert_eq!(r(json!({ "action": "cancel", "id": 3 })).unwrap(), "No alarm 3.");
        assert_eq!(r(json!({ "action": "cancel" })).unwrap(), "3 alarms deleted.");
        assert_eq!(r(json!({ "action": "snooze" })).unwrap(), "Nothing is ringing.");
    }
}

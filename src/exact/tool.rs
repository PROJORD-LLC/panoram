//! The main model's timer tool: the timers of [`super::timer`] (the same ones set by voice, with
//! the same limits), set with an optional label ("remind me in 10 minutes to call mom"), the time
//! left, the list, cancelling one or all, and stopping a ring. When one ends it rings until it's
//! stopped, and Pano says it with its label (engine.rs `on_ring`).

use super::{say, timer};
use serde_json::{json, Value};
use std::time::Duration;

/// The tool's name. Its description is the open model's (descriptions.rs), [`UNWRITTEN`] until then.
pub const TOOL: &str = "timer";

/// Until the open model's description is approved (projord-ai `python -m describe timer`, kept in
/// descriptions/timer.json), the tool goes with this mark: descriptions steer the model, so they
/// aren't written here.
pub const UNWRITTEN: &str = "(description not written yet)";

/// The tool's inputs, kept to names, types and limits: words describing them steer the model.
pub fn schema() -> Value {
    json!({
        "type": "object",
        "properties": {
            "action": { "type": "string", "enum": ["set", "left", "list", "cancel", "stop"] },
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
        "stop" => Ok(if crate::chime::stop_ring() { "The ring stopped.".into() } else { "Nothing is ringing.".into() }),
        other => Err(format!("Unknown action \"{other}\": set, left, list, cancel or stop.")),
    }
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
    let ring = crate::chime::ringing().then(|| "A timer that ended is ringing.".to_string());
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
        let _one = super::super::tests::TIMERS_IN_USE.lock().unwrap_or_else(|e| e.into_inner());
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
        assert_eq!(run(&json!({ "action": "list" })).unwrap(), "A timer that ended is ringing.");
        assert_eq!(run(&json!({ "action": "stop" })).unwrap(), "The ring stopped.");
        assert_eq!(run(&json!({ "action": "stop" })).unwrap(), "Nothing is ringing.");
        crate::chime::ring();
        assert_eq!(run(&json!({ "action": "cancel" })).unwrap(), "The ring stopped.");
        assert!(!crate::chime::ringing());
    }
}

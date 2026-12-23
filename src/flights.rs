//! Flight status: the main model's `flight_status` tool (owner, Dec 23, 2026). One flight by its
//! number (and day), or a route's departures, from accounts.projord.com/api/flights, which asks a
//! flight-data company (AeroDataBox first; the company can change there without touching this
//! file) and answers in one shape.
//!
//! - **Times** come in each airport's own time with its offset, so they're said as local time
//!   at that airport without a time-zone table here.
//! - **A paid feature** (projord-accounts docs/USAGE.md, "Paid features"): a paid plan's usage
//!   or credit packs cover it, never Free's own usage. Free without credits gets Projord's one
//!   line ("Flight status comes with a paid plan or credits."), which the model says; that
//!   doesn't mark the person's usage as out. A paid plan with nothing left is out of usage as
//!   anywhere else.
//! - **Needs a Projord sign-in**, whatever AI answers: the company's key stays on Projord's server.
//! - Only the flight number, day and airports leave the computer, and only to Projord, which
//!   passes them to the company.
//!
//! The service: projord-accounts repo, worker/flights.js.

use crate::account::ACCOUNTS_URL; // gate: an import
use anyhow::{anyhow, bail, Result};
use chrono::{DateTime, FixedOffset};
use serde_json::{json, Value};
use std::time::Duration;

/// The tool's name. Its description is the open model's (descriptions.rs), [`UNWRITTEN`] until then.
pub const TOOL: &str = "flight_status";
/// Its id as one of Projord's built-in connectors (connectors `ALWAYS_ON`, items `connector:flights`).
pub const ID: &str = "flights";

/// Until the open model's description is approved (projord-ai `python -m describe flight_status`,
/// kept in descriptions/flight_status.json), the tool goes with this mark: descriptions steer the
/// model, so they aren't written here.
pub const UNWRITTEN: &str = "(description not written yet)";

/// Projord's flight lookups get this long (each company gets 6 s there).
const TIMEOUT: Duration = Duration::from_secs(10);

/// The tool's inputs: a flight number, or a route (from, optionally to), with a day and for a
/// route a time. Kept to types and formats: words describing them steer the model.
pub fn schema() -> Value {
    json!({
        "type": "object",
        "properties": {
            "flight": { "type": "string" },
            "date": { "type": "string", "format": "date" },
            "from": { "type": "string" },
            "to": { "type": "string" },
            "time": { "type": "string", "pattern": "^\\d{1,2}:\\d{2}$" }
        }
    })
}

/// One end of a flight: an airport, with its times in the airport's own time.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct End {
    /// "ORD"
    pub airport: String,
    /// "O'Hare"
    pub name: String,
    pub city: String,
    /// "America/Chicago"
    pub time_zone: String,
    pub terminal: String,
    pub gate: String,
    /// Arrival only: the baggage belt.
    pub baggage: String,
    pub scheduled: Option<DateTime<FixedOffset>>,
    pub estimated: Option<DateTime<FixedOffset>>,
    pub actual: Option<DateTime<FixedOffset>>,
    /// Late (positive) or early (negative), against the schedule.
    pub delay_minutes: Option<i64>,
}

impl End {
    /// The time it happened, else the time expected, else the schedule's.
    pub fn best(&self) -> Option<DateTime<FixedOffset>> {
        self.actual.or(self.estimated).or(self.scheduled)
    }
}

/// Where a flight in the air is.
#[derive(Debug, Clone, PartialEq)]
pub struct Position {
    pub lat: f64,
    pub lon: f64,
    pub altitude_ft: Option<i64>,
    pub speed_kt: Option<i64>,
}

/// A flight's status, from Projord's one list.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Status {
    Scheduled,
    CheckIn,
    Boarding,
    GateClosed,
    Departed,
    EnRoute,
    Approaching,
    Delayed,
    Arrived,
    Cancelled,
    Diverted,
    Unknown,
}

impl Status {
    fn read(s: &str) -> Status {
        match s {
            "scheduled" => Status::Scheduled,
            "check_in" => Status::CheckIn,
            "boarding" => Status::Boarding,
            "gate_closed" => Status::GateClosed,
            "departed" => Status::Departed,
            "en_route" => Status::EnRoute,
            "approaching" => Status::Approaching,
            "delayed" => Status::Delayed,
            "arrived" => Status::Arrived,
            "cancelled" => Status::Cancelled,
            "diverted" => Status::Diverted,
            _ => Status::Unknown,
        }
    }

    /// In plain words, as the results say it.
    pub fn words(self) -> &'static str {
        match self {
            Status::Scheduled => "scheduled",
            Status::CheckIn => "check-in open",
            Status::Boarding => "boarding",
            Status::GateClosed => "gate closed",
            Status::Departed => "departed",
            Status::EnRoute => "in the air",
            Status::Approaching => "about to land",
            Status::Delayed => "delayed",
            Status::Arrived => "landed",
            Status::Cancelled => "cancelled",
            Status::Diverted => "diverted",
            Status::Unknown => "status unknown",
        }
    }

    /// Off the ground and not yet landed.
    pub fn in_the_air(self) -> bool {
        matches!(self, Status::Departed | Status::EnRoute | Status::Approaching)
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Flight {
    /// "UA1234"
    pub number: String,
    pub airline: String,
    pub status: Status,
    pub departure: Option<End>,
    pub arrival: Option<End>,
    pub position: Option<Position>,
    /// Times are updated live (false: the schedule only).
    pub live: bool,
}

impl Flight {
    /// How far along the flight is, 0 to 1, by time (for a flight in the air), or None.
    pub fn progress(&self, now: DateTime<FixedOffset>) -> Option<f64> {
        if !self.status.in_the_air() {
            return match self.status {
                Status::Arrived => Some(1.0),
                _ => None,
            };
        }
        let off = self.departure.as_ref()?.best()?;
        let on = self.arrival.as_ref()?.best()?;
        let total = (on - off).num_seconds() as f64;
        if total <= 0.0 {
            return None;
        }
        Some(((now - off).num_seconds() as f64 / total).clamp(0.0, 1.0))
    }
}

/// What a lookup found.
#[derive(Debug, Clone, PartialEq)]
pub struct Found {
    pub flights: Vec<Flight>,
    /// Answered from Projord's cache (not counted).
    pub cached: bool,
}

/// A time as the service sends it: "2026-12-24T14:05-06:00", seconds optional.
pub fn parse_time(s: &str) -> Option<DateTime<FixedOffset>> {
    let s = s.trim();
    DateTime::parse_from_rfc3339(s)
        .ok()
        .or_else(|| DateTime::parse_from_str(s, "%Y-%m-%dT%H:%M%:z").ok())
}

fn read_end(v: &Value) -> Option<End> {
    if !v.is_object() {
        return None;
    }
    let s = |k: &str| v[k].as_str().unwrap_or("").trim().to_string();
    let t = |k: &str| v[k].as_str().and_then(parse_time);
    Some(End {
        airport: s("airport"),
        name: s("name"),
        city: s("city"),
        time_zone: s("time_zone"),
        terminal: s("terminal"),
        gate: s("gate"),
        baggage: s("baggage"),
        scheduled: t("scheduled"),
        estimated: t("estimated"),
        actual: t("actual"),
        delay_minutes: v["delay_minutes"].as_i64(),
    })
}

/// The service's answer: `{ flights: [...], cached }` (worker/flights.js, "the one shape").
pub fn read(v: &Value) -> Found {
    let flights = v["flights"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|f| {
            let number = f["number"].as_str()?.trim().to_string();
            if number.is_empty() {
                return None;
            }
            let p = &f["position"];
            Some(Flight {
                number,
                airline: f["airline"].as_str().unwrap_or("").to_string(),
                status: Status::read(f["status"].as_str().unwrap_or("")),
                departure: read_end(&f["departure"]),
                arrival: read_end(&f["arrival"]),
                position: match (p["lat"].as_f64(), p["lon"].as_f64()) {
                    (Some(lat), Some(lon)) => Some(Position { lat, lon, altitude_ft: p["altitude_ft"].as_i64(), speed_kt: p["speed_kt"].as_i64() }),
                    _ => None,
                },
                live: f["live"].as_bool().unwrap_or(false),
            })
        })
        .collect();
    Found { flights, cached: v["cached"].as_bool().unwrap_or(false) }
}

/// "2:05 PM", or "Thu Dec 24, 2:05 PM" when the day differs from `day_of`.
fn clock(t: DateTime<FixedOffset>, day_of: Option<DateTime<FixedOffset>>) -> String {
    let same_day = day_of.is_some_and(|d| d.date_naive() == t.date_naive());
    if same_day {
        t.format("%-I:%M %p").to_string()
    } else {
        t.format("%a %b %-d, %-I:%M %p").to_string()
    }
}

/// "UTC-6", "UTC+5:30".
fn offset(t: DateTime<FixedOffset>) -> String {
    let secs = t.offset().local_minus_utc();
    let (sign, secs) = if secs < 0 { ('-', -secs) } else { ('+', secs) };
    let (h, m) = (secs / 3600, (secs % 3600) / 60);
    if m == 0 {
        format!("UTC{sign}{h}")
    } else {
        format!("UTC{sign}{h}:{m:02}")
    }
}

/// "37 minutes late", "on time", "5 minutes early".
fn delay_words(m: i64) -> String {
    match m {
        0 => "on time".into(),
        1 => "1 minute late".into(),
        -1 => "1 minute early".into(),
        m if m > 0 => format!("{m} minutes late"),
        m => format!("{} minutes early", -m),
    }
}

/// One end as a line: where, then the times, all in that airport's local time.
fn end_line(e: &End, leaves: bool, cancelled: bool) -> String {
    let mut where_ = if e.name.is_empty() { e.airport.clone() } else { format!("{} ({})", e.name, e.airport) };
    if !e.city.is_empty() && !e.name.contains(&e.city) {
        where_ = format!("{where_}, {}", e.city);
    }
    let mut out = format!("{} {where_}", if leaves { "From" } else { "To" });
    for (label, v) in [("terminal", &e.terminal), ("gate", &e.gate), ("baggage belt", &e.baggage)] {
        if !v.is_empty() {
            out.push_str(&format!(", {label} {v}"));
        }
    }
    let day = e.scheduled.or(e.best());
    let mut times = Vec::new();
    if let Some(t) = e.scheduled {
        times.push(format!("scheduled {}", clock(t, None)));
    }
    if !cancelled {
        if let Some(t) = e.actual {
            times.push(format!("{} {}", if leaves { "left" } else { "landed" }, clock(t, day)));
        } else if let Some(t) = e.estimated {
            times.push(format!("expected {}", clock(t, day)));
        }
        if let Some(m) = e.delay_minutes.filter(|_| e.actual.is_some() || e.estimated.is_some()) {
            times.push(delay_words(m));
        }
    }
    if !times.is_empty() {
        out.push_str(&format!(": {}", times.join(", ")));
    }
    if let Some(t) = e.best() {
        let zone = if e.time_zone.is_empty() { String::new() } else { format!("{}, ", e.time_zone) };
        out.push_str(&format!(" (local time there, {zone}{})", offset(t)));
    }
    out
}

/// The results as the model reads them: one block per flight.
pub fn for_model(found: &Found) -> String {
    if found.flights.is_empty() {
        return "No flight found for that.".into();
    }
    let mut out = String::new();
    for f in &found.flights {
        let who = if f.airline.is_empty() { f.number.clone() } else { format!("{} ({})", f.number, f.airline) };
        out.push_str(&format!("{who}: {}", f.status.words()));
        if !f.live && !matches!(f.status, Status::Cancelled | Status::Arrived) {
            out.push_str(" (schedule only, no live updates for this flight)");
        }
        out.push('\n');
        let cancelled = f.status == Status::Cancelled;
        if let Some(d) = &f.departure {
            out.push_str(&end_line(d, true, cancelled));
            out.push('\n');
        }
        if let Some(a) = &f.arrival {
            out.push_str(&end_line(a, false, cancelled));
            out.push('\n');
        }
        if let Some(p) = f.position.as_ref().filter(|_| f.status.in_the_air()) {
            let mut bits = Vec::new();
            if let Some(a) = p.altitude_ft {
                bits.push(format!("{} feet", group(a)));
            }
            if let Some(s) = p.speed_kt {
                bits.push(format!("{s} knots"));
            }
            if !bits.is_empty() {
                out.push_str(&format!("Now at {}\n", bits.join(", ")));
            }
        }
        out.push('\n');
    }
    out.trim_end().to_string()
}

/// 36000 -> "36,000".
fn group(n: i64) -> String {
    let s = n.abs().to_string();
    let mut out = String::new();
    for (i, c) in s.chars().enumerate() {
        if i > 0 && (s.len() - i) % 3 == 0 {
            out.push(',');
        }
        out.push(c);
    }
    if n < 0 {
        format!("-{out}")
    } else {
        out
    }
}

/// What a lookup comes back as.
#[derive(Debug)]
pub enum Reply {
    Found(Found),
    /// Projord's line when neither a paid plan nor credits cover it: said as it is.
    NeedsPlanOrCredits(String),
}

/// The line when Projord's own message is missing or unusable.
const NEEDS_PLAN: &str = "Flight status comes with a paid plan or credits.";

/// Reads Projord's answer. 402 needs_plan_or_credits is a reply, not an error, and leaves the
/// usage as it is; 429 out_of_usage is [`crate::projord::OutOfUsage`], as for anything else.
pub fn reply(status: u16, body: &str) -> Result<Reply> {
    match status {
        200..=299 => {
            let v: Value = serde_json::from_str(body).map_err(|e| anyhow!("Projord's flight status sent back bad JSON: {e}"))?;
            Ok(Reply::Found(read(&v)))
        }
        402 => {
            let v: Value = serde_json::from_str(body).unwrap_or(Value::Null);
            if v["error"]["code"] != "needs_plan_or_credits" {
                bail!("Projord's flight status refused (HTTP 402)");
            }
            let m = v["error"]["message"].as_str().map(str::trim).filter(|m| !m.is_empty() && m.len() <= 200 && !m.contains(['\n', '<']));
            Ok(Reply::NeedsPlanOrCredits(m.unwrap_or(NEEDS_PLAN).to_string()))
        }
        429 => match crate::projord::out_of_usage(body) {
            Some(out) => Err(out.into()),
            None => bail!("Projord's flight status is busy (HTTP 429)"),
        },
        400 => bail!("Projord couldn't read that flight request: {}", message_of(body)),
        _ => bail!("Projord's flight status failed (HTTP {status}): {}", message_of(body)),
    }
}

fn message_of(body: &str) -> String {
    serde_json::from_str::<Value>(body)
        .ok()
        .and_then(|v| v["error"]["message"].as_str().map(str::to_string))
        .unwrap_or_else(|| body.chars().take(200).collect())
}

/// The request body from the tool's inputs: only the fields given, trimmed.
pub fn request_body(args: &Value) -> Value {
    let mut body = serde_json::Map::new();
    for k in ["flight", "date", "from", "to", "time"] {
        if let Some(v) = args[k].as_str().map(str::trim).filter(|v| !v.is_empty()) {
            body.insert(k.into(), Value::String(v.chars().take(40).collect()));
        }
    }
    Value::Object(body)
}

/// Looks a flight up through Projord. Errors: signed out, terms to agree to first, out of usage
/// ([`crate::projord::OutOfUsage`]), or the lookup couldn't be done.
pub fn look_up(args: &Value) -> Result<Reply> {
    let body = request_body(args);
    if body.as_object().is_none_or(|b| !b.contains_key("flight") && !b.contains_key("from")) {
        bail!("needs a flight number, or the airport it leaves from");
    }
    crate::agreement::require()?;
    let url = format!("{ACCOUNTS_URL}/api/flights");
    crate::gate::check(&url)?;
    let t = std::time::Instant::now();
    for attempt in 0..2 {
        let token = crate::account::access_token()?
            .ok_or_else(|| anyhow!("You're no longer signed in to your Projord account. Sign in again to check flights."))?;
        let res = crate::llm::agent()
            .post(&url)
            .config()
            .timeout_global(Some(TIMEOUT))
            .build()
            .header("authorization", format!("Bearer {token}"))
            .header("content-type", "application/json")
            .send_json(&body);
        let mut res = res.map_err(|e| anyhow!("Projord's flight status didn't answer: {e}"))?;
        let status = res.status().as_u16();
        let header = |name: &str| res.headers().get(name).and_then(|h| h.to_str().ok()).map(str::to_string);
        crate::projord::read_headers(header("x-projord-usage-left").as_deref(), header("x-projord-usage-resets").as_deref());
        let text = res.body_mut().read_to_string().unwrap_or_default();
        match status {
            // The sign-in was refused: refreshed once.
            401 if attempt == 0 => crate::account::drop_access_token(),
            403 if crate::account::note_agreement_body(&text) => return Err(crate::account::NeedsAgreement.into()),
            _ => {
                let r = reply(status, &text)?;
                if let Reply::Found(f) = &r {
                    crate::logs::append("flights", &format!("{} flights{} in {} ms", f.flights.len(), if f.cached { " (cached)" } else { "" }, t.elapsed().as_millis()));
                }
                return Ok(r);
            }
        }
    }
    bail!("Projord's flight status refused the sign-in")
}

#[cfg(test)]
mod tests {
    use super::*;

    /// What worker/flights.js sends back for UA1234 in the air (its check's fixture, read).
    fn in_the_air() -> Value {
        json!({
            "request": { "kind": "flight", "flight": "UA1234", "date": "2026-12-24" },
            "provider": "aerodatabox", "cached": false, "took_ms": 412,
            "flights": [{
                "number": "UA1234", "airline": "United Airlines", "status": "en_route", "live": true,
                "departure": { "airport": "ORD", "icao": "KORD", "name": "O'Hare", "city": "Chicago", "time_zone": "America/Chicago",
                    "terminal": "1", "gate": "B12", "scheduled": "2026-12-24T14:05-06:00", "estimated": null,
                    "actual": "2026-12-24T14:42-06:00", "delay_minutes": 37 },
                "arrival": { "airport": "LAX", "icao": "KLAX", "name": "Los Angeles", "city": "Los Angeles", "time_zone": "America/Los_Angeles",
                    "terminal": "7", "gate": "71A", "baggage": "5", "scheduled": "2026-12-24T16:30-08:00",
                    "estimated": "2026-12-24T16:52-08:00", "actual": null, "delay_minutes": 22 },
                "position": { "lat": 39.71, "lon": -104.12, "altitude_ft": 36000, "speed_kt": 471, "at": "2026-12-24 21:29Z" }
            }]
        })
    }

    #[test]
    fn reads_the_service_answer() {
        let f = read(&in_the_air());
        assert!(!f.cached);
        let x = &f.flights[0];
        assert_eq!(x.number, "UA1234");
        assert_eq!(x.status, Status::EnRoute);
        assert!(x.live);
        let d = x.departure.as_ref().unwrap();
        assert_eq!(d.gate, "B12");
        assert_eq!(d.actual.unwrap().to_rfc3339(), "2026-12-24T14:42:00-06:00");
        assert_eq!(d.delay_minutes, Some(37));
        assert_eq!(x.arrival.as_ref().unwrap().baggage, "5");
        assert_eq!(x.position.as_ref().unwrap().altitude_ft, Some(36000));
        assert_eq!(read(&json!({})).flights.len(), 0);
        assert_eq!(read(&json!({ "flights": [{ "number": "" }, { "status": "arrived" }] })).flights.len(), 0, "a flight with no number is dropped");
        assert_eq!(Status::read("something new"), Status::Unknown);
    }

    #[test]
    fn times_are_local_to_each_airport_with_their_offset() {
        let text = for_model(&read(&in_the_air()));
        assert!(text.starts_with("UA1234 (United Airlines): in the air\n"), "{text}");
        assert!(text.contains("From O'Hare (ORD), Chicago, terminal 1, gate B12: scheduled Thu Dec 24, 2:05 PM, left 2:42 PM, 37 minutes late (local time there, America/Chicago, UTC-6)"), "{text}");
        assert!(text.contains("To Los Angeles (LAX), terminal 7, gate 71A, baggage belt 5: scheduled Thu Dec 24, 4:30 PM, expected 4:52 PM, 22 minutes late (local time there, America/Los_Angeles, UTC-8)"), "{text}");
        assert!(text.contains("Now at 36,000 feet, 471 knots"), "{text}");
        assert!(!text.contains("http"));
    }

    #[test]
    fn cancelled_landed_and_schedule_only_read_plainly() {
        let mut v = in_the_air();
        v["flights"][0]["status"] = json!("cancelled");
        let text = for_model(&read(&v));
        assert!(text.contains(": cancelled\n"), "{text}");
        assert!(!text.contains("left ") && !text.contains("minutes late") && !text.contains("Now at"), "a cancelled flight has no times but its schedule: {text}");

        let mut v = in_the_air();
        v["flights"][0]["status"] = json!("arrived");
        v["flights"][0]["arrival"]["actual"] = json!("2026-12-24T16:28-08:00");
        v["flights"][0]["arrival"]["estimated"] = Value::Null;
        v["flights"][0]["arrival"]["delay_minutes"] = json!(-2);
        let text = for_model(&read(&v));
        assert!(text.contains("landed 4:28 PM, 2 minutes early"), "{text}");
        assert!(!text.contains("Now at"), "{text}");

        let mut v = in_the_air();
        v["flights"][0]["status"] = json!("scheduled");
        v["flights"][0]["live"] = json!(false);
        assert!(for_model(&read(&v)).contains("scheduled (schedule only, no live updates for this flight)"));
        assert_eq!(for_model(&read(&json!({ "flights": [] }))), "No flight found for that.");
        assert_eq!(offset(parse_time("2026-12-24T09:00+05:30").unwrap()), "UTC+5:30");
        assert_eq!(group(1234567), "1,234,567");
    }

    #[test]
    fn progress_follows_the_clock_while_in_the_air() {
        let f = &read(&in_the_air()).flights[0];
        // Left 14:42 CST (20:42Z), expected 16:52 PST (00:52Z): 250 minutes.
        let half = parse_time("2026-12-24T22:47:00Z").unwrap();
        assert!((f.progress(half).unwrap() - 0.5).abs() < 0.01);
        assert_eq!(f.progress(parse_time("2026-12-25T03:00:00Z").unwrap()), Some(1.0), "past the estimate stays at the end");
        let mut landed = f.clone();
        landed.status = Status::Arrived;
        assert_eq!(landed.progress(half), Some(1.0));
        let mut waiting = f.clone();
        waiting.status = Status::Boarding;
        assert_eq!(waiting.progress(half), None);
    }

    #[test]
    fn free_without_credits_gets_projords_line_not_out_of_usage() {
        let body = r#"{"error":{"code":"needs_plan_or_credits","message":"Flight status comes with a paid plan or credits.","paid_feature":true}}"#;
        match reply(402, body).unwrap() {
            Reply::NeedsPlanOrCredits(m) => assert_eq!(m, "Flight status comes with a paid plan or credits."),
            r => panic!("{r:?}"),
        }
        // A message that isn't fit to say is replaced by the built-in one.
        match reply(402, r#"{"error":{"code":"needs_plan_or_credits","message":"<b>x</b>"}}"#).unwrap() {
            Reply::NeedsPlanOrCredits(m) => assert_eq!(m, NEEDS_PLAN),
            r => panic!("{r:?}"),
        }
        assert!(reply(402, r#"{"error":{"code":"other"}}"#).is_err());
    }

    /// A spent paid plan (429 out_of_usage) goes through projord::out_of_usage, as search and the
    /// relay do; its own test covers that (it changes shared state, so it isn't repeated here).
    #[test]
    fn other_refusals_are_errors_that_say_why() {
        assert!(reply(429, r#"{"error":{"code":"rate_limited","message":"Please wait 3s and try again."}}"#).is_err_and(|e| !crate::projord::is_out(&e)));
        let e = reply(502, r#"{"error":{"code":"flights_unreachable","message":"Projord's flight status didn't answer. Please try again."}}"#).unwrap_err();
        assert!(format!("{e:#}").contains("didn't answer"), "{e:#}");
        let e = reply(400, r#"{"error":{"code":"body_invalid","message":"Send { \"flight\": \"UA1234\" }"}}"#).unwrap_err();
        assert!(format!("{e:#}").contains("couldn't read"), "{e:#}");
        assert!(matches!(reply(200, &in_the_air().to_string()).unwrap(), Reply::Found(f) if f.flights.len() == 1));
    }

    #[test]
    fn only_the_given_fields_are_sent() {
        let b = request_body(&json!({ "flight": " UA 1234 ", "date": "2026-12-24", "to": "", "extra": "x", "from": null }));
        assert_eq!(b, json!({ "flight": "UA 1234", "date": "2026-12-24" }));
        assert!(look_up(&json!({ "date": "2026-12-24" })).is_err_and(|e| e.to_string().contains("flight number")));
    }
}

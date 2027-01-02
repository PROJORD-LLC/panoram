//! The upcoming meeting (calls-messages-plan.md section 3, "Widgets"): when a connected calendar
//! or meeting service (Google Calendar, Zoom, Microsoft 365, or any other) answers with meetings,
//! the next one to start shows in the list widget under Pano's words: a clock face at its start
//! time, its title, when and with whom, and the service it's on. Nothing is kept: it's read from
//! that one answer.
//!
//! A meeting is any event in the answer with a start time and a way to join (a Meet, Zoom or
//! Teams link, or the service's own join field). Start times come as the services write them:
//! RFC 3339 with an offset or Z (Google, Zoom), or a bare time with its `timeZone` (Microsoft).

use crate::widgets::list::{Item, Pic};
use chrono::{DateTime, Local, NaiveDateTime, TimeZone, Timelike, Utc};
use serde_json::Value;

/// One meeting found in a service's answer.
#[derive(Debug, Clone, PartialEq)]
pub struct Meeting {
    pub title: String,
    pub start: DateTime<Utc>,
    /// Other people on it, by name or address.
    pub with: Vec<String>,
    /// The join link.
    pub link: String,
}

fn text<'a>(v: &'a Value, keys: &[&str]) -> Option<&'a str> {
    keys.iter().find_map(|k| v.get(*k).and_then(Value::as_str)).map(str::trim).filter(|s| !s.is_empty())
}

/// A start time as the services write it.
pub fn parse_start(v: &Value) -> Option<DateTime<Utc>> {
    let (s, zone) = match v {
        Value::String(s) => (s.as_str(), None),
        Value::Object(_) => (text(v, &["dateTime", "date_time"])?, text(v, &["timeZone", "time_zone"])),
        _ => return None,
    };
    if let Ok(t) = DateTime::parse_from_rfc3339(s.trim()) {
        return Some(t.with_timezone(&Utc));
    }
    let naive = NaiveDateTime::parse_from_str(s.trim().split('.').next()?, "%Y-%m-%dT%H:%M:%S").ok()?;
    match zone {
        None | Some("UTC") | Some("Etc/UTC") => Some(Utc.from_utc_datetime(&naive)),
        Some(z) => z.parse::<chrono_tz::Tz>().ok()?.from_local_datetime(&naive).earliest().map(|t| t.with_timezone(&Utc)),
    }
}

/// The join link of an event, from the fields Google, Zoom and Microsoft use, or a meeting
/// service's link anywhere in its text fields.
fn join_link(o: &Value) -> Option<String> {
    let direct = text(o, &["hangoutLink", "join_url", "joinUrl", "joinWebUrl", "meetingUrl", "meeting_url"]).map(str::to_string);
    let nested = o.pointer("/onlineMeeting/joinUrl").and_then(Value::as_str).map(str::to_string).or_else(|| {
        o.pointer("/conferenceData/entryPoints")?.as_array()?.iter().find(|e| e["entryPointType"] == "video").and_then(|e| e["uri"].as_str()).map(str::to_string)
    });
    direct.or(nested).or_else(|| {
        ["location", "description", "body"].iter().filter_map(|k| o.get(*k).and_then(Value::as_str)).find_map(|s| {
            s.split_whitespace().find(|w| ["meet.google.com/", "zoom.us/j/", "teams.microsoft.com/l/meetup-join"].iter().any(|h| w.contains(h))).map(|w| w.trim_matches(|c: char| c == '<' || c == '>' || c == '"').to_string())
        })
    })
}

fn people_on(o: &Value) -> Vec<String> {
    let list = o.get("attendees").or_else(|| o.get("participants")).and_then(Value::as_array);
    list.map(|a| {
        a.iter()
            .filter(|p| p["self"] != true && p["organizer"] != true)
            .filter_map(|p| text(p, &["displayName", "name"]).or_else(|| text(p, &["email"])).or_else(|| p.pointer("/emailAddress/name").and_then(Value::as_str)).or_else(|| p.pointer("/emailAddress/address").and_then(Value::as_str)).map(str::to_string))
            .collect()
    })
    .unwrap_or_default()
}

fn walk(v: &Value, out: &mut Vec<Meeting>, depth: usize) {
    if depth > 8 || out.len() > 100 {
        return;
    }
    match v {
        Value::Array(a) => a.iter().for_each(|x| walk(x, out, depth + 1)),
        Value::Object(o) => {
            let start = o.get("start").or_else(|| o.get("start_time")).or_else(|| o.get("startTime")).and_then(parse_start);
            if let (Some(start), Some(link)) = (start, join_link(v)) {
                let title = text(v, &["summary", "subject", "topic", "title"]).unwrap_or("Meeting").to_string();
                out.push(Meeting { title, start, with: people_on(v), link });
                return;
            }
            o.values().for_each(|x| walk(x, out, depth + 1));
        }
        _ => {}
    }
}

/// The next meeting to start after `now` in a service's answer.
pub fn next_in(answer: &Value, now: DateTime<Utc>) -> Option<Meeting> {
    let mut all = vec![];
    walk(answer, &mut all, 0);
    all.into_iter().filter(|m| m.start > now).min_by_key(|m| m.start)
}

/// The service a join link belongs to, by name.
fn service_of(link: &str) -> &'static str {
    if link.contains("meet.google.com") {
        "Google Meet"
    } else if link.contains("zoom.us") {
        "Zoom"
    } else if link.contains("teams.microsoft.com") || link.contains("teams.live.com") {
        "Microsoft Teams"
    } else {
        "Online meeting"
    }
}

/// The list widget's item for a meeting: a clock face at its local start time, then its title,
/// when and with whom, and the service.
pub fn item(m: &Meeting) -> Item {
    let local = m.start.with_timezone(&Local);
    let day = local.format("%A %-I:%M %p").to_string();
    let names = m.with.iter().take(3).map(String::as_str).collect::<Vec<_>>().join(", ");
    let more = m.with.len().saturating_sub(3);
    let when = match (m.with.is_empty(), more) {
        (true, _) => day,
        (false, 0) => crate::lang::tr(&format!("{} with {}", day, names)).into_owned(),
        (false, n) => crate::lang::tr(&format!("{} with {} and {} more", day, names, n)).into_owned(),
    };
    Item { pic: Pic::Clock((local.hour() * 60 + local.minute()) as u16), lines: vec![m.title.clone(), when, service_of(&m.link).to_string()] }
}

/// After a connected service's answer (connectors/mod.rs): its next meeting, as the list widget's item.
pub fn from_answer(answer: &Value) -> Option<Item> {
    next_in(answer, Utc::now()).map(|m| item(&m))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn at(s: &str) -> DateTime<Utc> {
        DateTime::parse_from_rfc3339(s).unwrap().with_timezone(&Utc)
    }

    #[test]
    fn reads_each_services_start_time() {
        assert_eq!(parse_start(&json!({ "dateTime": "2027-01-07T15:00:00-06:00" })), Some(at("2027-01-07T21:00:00Z")), "Google");
        assert_eq!(parse_start(&json!("2027-01-07T21:00:00Z")), Some(at("2027-01-07T21:00:00Z")), "Zoom");
        assert_eq!(parse_start(&json!({ "dateTime": "2027-01-07T21:00:00.0000000", "timeZone": "UTC" })), Some(at("2027-01-07T21:00:00Z")), "Microsoft");
        assert_eq!(parse_start(&json!({ "dateTime": "2027-01-07T15:00:00", "timeZone": "America/Chicago" })), Some(at("2027-01-07T21:00:00Z")));
        assert_eq!(parse_start(&json!({ "date": "2027-01-07" })), None, "an all-day event isn't a meeting");
    }

    #[test]
    fn the_next_meeting_with_a_way_to_join() {
        let now = at("2027-01-05T12:00:00Z");
        let answer = json!({ "items": [
            { "summary": "Past", "start": { "dateTime": "2027-01-04T15:00:00Z" }, "hangoutLink": "https://meet.google.com/abc" },
            { "summary": "Dentist", "start": { "dateTime": "2027-01-06T09:00:00Z" }, "location": "Main St" },
            { "summary": "Later", "start": { "dateTime": "2027-01-09T15:00:00Z" }, "hangoutLink": "https://meet.google.com/xyz" },
            { "subject": "Plan with Sara", "start": { "dateTime": "2027-01-07T21:00:00", "timeZone": "UTC" },
              "onlineMeeting": { "joinUrl": "https://teams.microsoft.com/l/meetup-join/1" },
              "attendees": [{ "emailAddress": { "name": "Sara Lee", "address": "sara@example.com" } }] }
        ]});
        let m = next_in(&answer, now).expect("a meeting");
        assert_eq!(m.title, "Plan with Sara");
        assert_eq!(m.with, vec!["Sara Lee"]);
        assert_eq!(service_of(&m.link), "Microsoft Teams");
        let item = item(&m);
        assert!(matches!(item.pic, Pic::Clock(_)));
        assert_eq!(item.lines[2], "Microsoft Teams");
        assert!(item.lines[1].contains("with Sara Lee"), "{:?}", item.lines);
        assert_eq!(next_in(&json!({ "items": [] }), now), None);
    }

    #[test]
    fn a_link_in_the_location_counts() {
        let m = next_in(&json!([{ "topic": "Standup", "start_time": "2027-01-08T15:00:00Z", "location": "Join: https://zoom.us/j/123 " }]), at("2027-01-01T00:00:00Z")).unwrap();
        assert_eq!(m.link, "https://zoom.us/j/123");
        assert_eq!(service_of(&m.link), "Zoom");
    }
}

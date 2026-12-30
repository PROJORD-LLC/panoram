//! Weather: the main model's `weather` tool (owner, Dec 26, 2026). A forecast for a named place,
//! or with none, for where this computer's internet connection is, from
//! accounts.projord.com/api/weather, which finds the place in Projord's own place list (or uses
//! the connection's approximate city) and asks MET Norway, answering in one shape.
//!
//! - **Where** comes from the request's words: the model passes the place it heard ("in Paris",
//!   "Springfield, Missouri"), and nothing for "the weather" or "in my area". With nothing, this
//!   computer's own location goes instead, when its system gives it (location.rs), rounded to
//!   about a kilometre; else Projord uses the connection's approximate city.
//! - **Free on every plan**: nothing is counted toward usage. Needs a Projord sign-in, which every
//!   copy has once it's agreed.
//! - Only the place named (or the computer's rounded position, or nothing) leaves the computer,
//!   and only to Projord. MET Norway gets
//!   the place's coordinates from Projord, rounded to about a kilometre, nothing about the person.
//! - **Units**: the forecast comes in °C and metres a second; temperatures are shown and given to
//!   the model in this computer's units (°F where the country uses them).
//!
//! The service: projord-accounts repo, worker/weather.js.

use anyhow::{anyhow, bail, Result};
use chrono::{DateTime, FixedOffset, NaiveDate};
use serde_json::{json, Value};
use std::time::Duration;

/// The tool's name. Its description is the open model's (descriptions.rs), [`UNWRITTEN`] until then.
pub const TOOL: &str = "weather";
/// Its id as one of Projord's built-in connectors (connectors `ALWAYS_ON`, items `connector:weather`).
pub const ID: &str = "weather";

/// Until the open model's description is approved (projord-ai `python -m describe weather`), the
/// tool goes with this mark: descriptions steer the model, so they aren't written here.
pub const UNWRITTEN: &str = "(description not written yet)";

/// Projord's weather gets this long (MET Norway gets 6 s there).
const TIMEOUT: Duration = Duration::from_secs(10);

/// The tool's inputs: the place, when one was named. Kept to types: words describing them steer
/// the model.
pub fn schema() -> Value {
    json!({
        "type": "object",
        "properties": {
            "place": { "type": "string" }
        }
    })
}

/// The sky, from one short list.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Sky {
    Clear,
    PartlyCloudy,
    #[default]
    Cloudy,
    Fog,
    Rain,
    Sleet,
    Snow,
    Thunder,
}

impl Sky {
    /// Every sky, in the order widget packs number them.
    pub const ALL: [Sky; 8] = [Sky::Clear, Sky::PartlyCloudy, Sky::Cloudy, Sky::Fog, Sky::Rain, Sky::Sleet, Sky::Snow, Sky::Thunder];

    /// Its number for widget packs.
    pub fn index(self) -> usize {
        Sky::ALL.iter().position(|s| *s == self).unwrap_or(2)
    }

    fn read(s: &str) -> Sky {
        match s {
            "clear" => Sky::Clear,
            "partly_cloudy" => Sky::PartlyCloudy,
            "fog" => Sky::Fog,
            "rain" => Sky::Rain,
            "sleet" => Sky::Sleet,
            "snow" => Sky::Snow,
            "thunder" => Sky::Thunder,
            _ => Sky::Cloudy,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct Place {
    /// "Springfield"
    pub name: String,
    /// "Missouri"
    pub region: String,
    /// "United States"
    pub country: String,
    /// "US"
    pub country_code: String,
    /// "America/Chicago"
    pub time_zone: String,
    /// No place was named: this is the connection's approximate city.
    pub from_connection: bool,
    /// No place was named: this is where the computer's location setting says it is.
    pub from_computer: bool,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct Now {
    pub at: Option<DateTime<FixedOffset>>,
    pub temp_c: f32,
    pub sky: Sky,
    pub night: bool,
    /// "light rain showers"
    pub words: String,
    pub wind_ms: f32,
    /// Rain (or snow, as water) in the next hour.
    pub rain_mm: f32,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct Hour {
    pub at: Option<DateTime<FixedOffset>>,
    pub temp_c: f32,
    pub sky: Sky,
    pub night: bool,
    pub rain_mm: f32,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Day {
    /// In the place's own time; the first is today (what's left of it).
    pub date: NaiveDate,
    pub high_c: f32,
    pub low_c: f32,
    pub sky: Sky,
    pub words: String,
    pub rain_mm: f32,
}

/// A forecast, as Projord sends it.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Forecast {
    pub place: Place,
    pub now: Now,
    pub hours: Vec<Hour>,
    pub days: Vec<Day>,
    /// Who made it, shown with it: "MET Norway".
    pub credit: String,
}

fn f(v: &Value) -> f32 {
    v.as_f64().unwrap_or(0.0) as f32
}
fn s(v: &Value) -> String {
    v.as_str().unwrap_or_default().to_string()
}
fn time(v: &Value) -> Option<DateTime<FixedOffset>> {
    v.as_str().and_then(|t| DateTime::parse_from_str(&format!("{t}:00"), "%Y-%m-%dT%H:%M%:z:%S").ok().or_else(|| DateTime::parse_from_rfc3339(t).ok()))
}

/// Projord's answer as a forecast.
pub fn read(v: &Value) -> Forecast {
    let p = &v["place"];
    let n = &v["now"];
    Forecast {
        place: Place {
            name: s(&p["name"]),
            region: s(&p["region"]),
            country: s(&p["country"]),
            country_code: s(&p["country_code"]),
            time_zone: s(&p["time_zone"]),
            from_connection: p["from_connection"].as_bool().unwrap_or(false),
            from_computer: p["from_computer"].as_bool().unwrap_or(false),
        },
        now: Now {
            at: time(&n["at"]),
            temp_c: f(&n["temp_c"]),
            sky: Sky::read(n["sky"].as_str().unwrap_or_default()),
            night: n["night"].as_bool().unwrap_or(false),
            words: s(&n["words"]),
            wind_ms: f(&n["wind_ms"]),
            rain_mm: f(&n["rain_mm"]),
        },
        hours: v["hours"]
            .as_array()
            .into_iter()
            .flatten()
            .map(|h| Hour { at: time(&h["at"]), temp_c: f(&h["temp_c"]), sky: Sky::read(h["sky"].as_str().unwrap_or_default()), night: h["night"].as_bool().unwrap_or(false), rain_mm: f(&h["rain_mm"]) })
            .collect(),
        days: v["days"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|d| {
                Some(Day {
                    date: NaiveDate::parse_from_str(d["date"].as_str()?, "%Y-%m-%d").ok()?,
                    high_c: f(&d["high_c"]),
                    low_c: f(&d["low_c"]),
                    sky: Sky::read(d["sky"].as_str().unwrap_or_default()),
                    words: s(&d["words"]),
                    rain_mm: f(&d["rain_mm"]),
                })
            })
            .collect(),
        credit: v["credit"].as_str().filter(|c| !c.is_empty()).unwrap_or("MET Norway").to_string(),
    }
}

/// Countries that give temperatures in Fahrenheit.
const FAHRENHEIT: &[&str] = &["US", "LR", "MM", "BS", "BZ", "KY", "PW", "FM", "MH"];

/// Whether temperatures are shown in °F: this computer's country uses them.
pub fn fahrenheit() -> bool {
    crate::training_voice::region().is_some_and(|r| FAHRENHEIT.contains(&r.as_str()))
}

/// A temperature in the units asked for, whole degrees: "37°".
pub fn degrees(c: f32, fahrenheit: bool) -> String {
    let v = if fahrenheit { c * 9.0 / 5.0 + 32.0 } else { c };
    // -0.4 rounds to "0°", not "-0°".
    format!("{}°", (v.round() + 0.0) as i32)
}

/// "Springfield, Missouri, United States"; a region named like the place is left out ("Tokyo, Japan").
pub fn place_words(p: &Place) -> String {
    let mut parts = vec![p.name.as_str()];
    if !p.region.is_empty() && p.region != p.name {
        parts.push(&p.region);
    }
    if !p.country.is_empty() {
        parts.push(&p.country);
    }
    parts.retain(|s| !s.is_empty());
    parts.join(", ")
}

/// The forecast as the model reads it, in this computer's units first.
pub fn for_model(w: &Forecast, fahrenheit: bool) -> String {
    let t = |c: f32| {
        let other = !fahrenheit;
        format!("{} ({}{})", unit(c, fahrenheit), degrees(c, other), if other { "F" } else { "C" })
    };
    let words = place_words(&w.place);
    let mut out = format!("Weather for {}", if words.is_empty() { "this computer's location" } else { &words });
    if w.place.from_computer {
        out.push_str(" (no place was named: this is where this computer is, from its own location setting)");
    } else if w.place.from_connection {
        out.push_str(" (no place was named: this is the approximate city of this computer's internet connection, so name it when answering)");
    }
    out.push_str(&format!(". Times are local there ({}).\n", w.place.time_zone));
    let hm = |at: Option<DateTime<FixedOffset>>| at.map(|a| a.format("%H:%M").to_string()).unwrap_or_default();
    let n = &w.now;
    out.push_str(&format!("Now ({}): {}, {}, wind {:.0} km/h ({:.0} mph)", hm(n.at), t(n.temp_c), n.words, n.wind_ms * 3.6, n.wind_ms * 2.237));
    out.push_str(&if n.rain_mm > 0.0 { format!(", {:.1} mm of rain or snow in the next hour.\n", n.rain_mm) } else { ", no rain in the next hour.\n".to_string() });
    if !w.hours.is_empty() {
        let hours: Vec<String> = w.hours.iter().map(|h| format!("{} {}{}", hm(h.at), unit(h.temp_c, fahrenheit), if h.rain_mm > 0.0 { format!(" {:.1} mm", h.rain_mm) } else { String::new() })).collect();
        out.push_str(&format!("Next hours: {}.\n", hours.join(", ")));
    }
    for (i, d) in w.days.iter().enumerate() {
        let name = if i == 0 { "Rest of today".to_string() } else { d.date.format("%A %B %-d").to_string() };
        out.push_str(&format!("{name}: high {}, low {}, {}", t(d.high_c), t(d.low_c), d.words));
        out.push_str(&if d.rain_mm > 0.0 { format!(", {:.1} mm of rain or snow.\n", d.rain_mm) } else { ", dry.\n".to_string() });
    }
    out.push_str(&format!("Forecast by {}. The weather widget shows it under your answer.", w.credit));
    out
}

/// "37 °F".
fn unit(c: f32, fahrenheit: bool) -> String {
    format!("{} {}", degrees(c, fahrenheit).trim_end_matches('°'), if fahrenheit { "°F" } else { "°C" })
}

/// Reads Projord's answer. A place not found or not known is an error whose words the model
/// reads (it asks which place); 429 is out of usage or the rate limit.
pub fn reply(status: u16, body: &str) -> Result<Forecast> {
    match status {
        200..=299 => {
            let v: Value = serde_json::from_str(body).map_err(|e| anyhow!("Projord's weather sent back bad JSON: {e}"))?;
            Ok(read(&v))
        }
        429 => match crate::projord::out_of_usage(body) {
            Some(out) => Err(out.into()),
            None => bail!("Projord's weather is busy (HTTP 429)"),
        },
        404 | 422 => bail!("{}", message_of(body)),
        _ => bail!("Projord's weather failed (HTTP {status}): {}", message_of(body)),
    }
}

fn message_of(body: &str) -> String {
    serde_json::from_str::<Value>(body)
        .ok()
        .and_then(|v| v["error"]["message"].as_str().map(str::to_string))
        .unwrap_or_else(|| body.chars().take(200).collect())
}

/// The request body: the place, trimmed, when one was named; with none, where this computer
/// is (`here`, already rounded to about a kilometre), when its system gave it; else the place the
/// person said they live (`home`, profile.rs), kept from when they said it. Only with none of
/// these does Projord use the connection's approximate city, which can be a city they don't live in
/// (Dec 26, 2026).
pub fn request_body(args: &Value, here: impl FnOnce() -> Option<crate::location::Here>, home: impl FnOnce() -> Option<String>) -> Value {
    let named = |p: &str| json!({ "place": p.chars().take(80).collect::<String>() });
    match args["place"].as_str().map(str::trim).filter(|p| !p.is_empty()) {
        Some(p) => named(p),
        None => match here() {
            Some(h) => json!({ "lat": h.lat, "lon": h.lon }),
            None => home().filter(|p| !p.trim().is_empty()).map_or_else(|| json!({}), |p| named(p.trim())),
        },
    }
}

/// Looks the weather up through Projord. Errors: signed out, terms to agree to first, the place
/// not found, or the lookup couldn't be done.
pub fn look_up(args: &Value) -> Result<Forecast> {
    crate::agreement::require()?;
    let body = request_body(args, crate::location::here, crate::profile::home_place);
    let t = std::time::Instant::now();
    let answer = crate::account::api(crate::account::Method::Post, "/api/weather", Some(&body))
        .timeout(TIMEOUT)
        .unreachable(|e| anyhow!("Projord's weather didn't answer: {e}"))
        .reply()?
        .ok_or_else(|| anyhow!("You're no longer signed in to your Projord account. Sign in again to check the weather."))?;
    if answer.status == 403 && crate::account::note_agreement_body(&answer.text) {
        return Err(crate::account::NeedsAgreement.into());
    }
    let w = reply(answer.status, &answer.text)?;
    crate::logs::append("weather", &format!("{} days in {} ms", w.days.len(), t.elapsed().as_millis()));
    Ok(w)
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// Projord's answer for Chicago, as worker/weather.js shapes it.
    pub(crate) fn sample_json() -> Value {
        json!({
            "place": { "name": "Chicago", "region": "Illinois", "country": "United States", "country_code": "US", "time_zone": "America/Chicago", "from_connection": true },
            "now": { "at": "2026-12-26T12:00-06:00", "temp_c": 3.1, "sky": "partly_cloudy", "night": false, "words": "partly cloudy", "wind_ms": 3.1, "rain_mm": 0 },
            "hours": (1..=12).map(|h| json!({ "at": format!("2026-12-26T{:02}:00-06:00", 12 + h), "temp_c": 3.0 - h as f64 * 0.3, "sky": if h > 6 { "rain" } else { "cloudy" }, "night": h > 5, "rain_mm": if h > 6 { 0.4 } else { 0.0 } })).collect::<Vec<_>>(),
            "days": [
                { "date": "2026-12-26", "high_c": 3.4, "low_c": 1.3, "sky": "partly_cloudy", "words": "partly cloudy", "rain_mm": 2.3 },
                { "date": "2026-12-27", "high_c": 5.8, "low_c": 0.6, "sky": "rain", "words": "light rain", "rain_mm": 4.5 },
                { "date": "2026-12-28", "high_c": 4.2, "low_c": -1.3, "sky": "cloudy", "words": "cloudy", "rain_mm": 0 },
                { "date": "2026-12-29", "high_c": -0.2, "low_c": -6.0, "sky": "snow", "words": "light snow", "rain_mm": 1.0 },
                { "date": "2026-12-30", "high_c": 3.5, "low_c": -2.3, "sky": "clear", "words": "clear", "rain_mm": 0 },
                { "date": "2026-12-31", "high_c": 3.5, "low_c": -0.7, "sky": "thunder", "words": "rain and thunder", "rain_mm": 8.0 },
                { "date": "2027-01-01", "high_c": 2.9, "low_c": -1.3, "sky": "fog", "words": "fog", "rain_mm": 0 }
            ],
            "updated_at": "2026-12-26T17:23:17Z",
            "credit": "MET Norway"
        })
    }

    pub(crate) fn sample() -> Forecast {
        read(&sample_json())
    }

    #[test]
    fn projords_answer_reads_whole() {
        let w = sample();
        assert_eq!(w.place.name, "Chicago");
        assert!(w.place.from_connection);
        assert_eq!(w.now.sky, Sky::PartlyCloudy);
        assert_eq!(w.now.at.unwrap().to_rfc3339(), "2026-12-26T12:00:00-06:00");
        assert_eq!(w.hours.len(), 12);
        assert_eq!(w.days.len(), 7);
        assert_eq!(w.days[3].sky, Sky::Snow);
        assert_eq!(w.days[1].date, NaiveDate::from_ymd_opt(2026, 12, 27).unwrap());
        assert_eq!(w.credit, "MET Norway");
        assert_eq!(read(&json!({})).credit, "MET Norway", "the credit always shows");
    }

    #[test]
    fn degrees_in_this_computers_units() {
        assert_eq!(degrees(3.1, false), "3°");
        assert_eq!(degrees(3.1, true), "38°");
        assert_eq!(degrees(-0.4, false), "0°");
        assert_eq!(degrees(-6.0, true), "21°");
    }

    #[test]
    fn the_model_reads_the_place_where_it_came_from_and_both_units() {
        let text = for_model(&sample(), true);
        assert!(text.starts_with("Weather for Chicago, Illinois, United States (no place was named"), "{text}");
        assert!(text.contains("Now (12:00): 38 °F (3°C), partly cloudy"), "{text}");
        assert!(text.contains("Rest of today: high 38 °F (3°C), low 34 °F (1°C), partly cloudy, 2.3 mm"), "{text}");
        assert!(text.contains("Monday December 28"), "{text}");
        assert!(text.contains("Forecast by MET Norway"));
        let mut named = sample();
        named.place.from_connection = false;
        assert!(!for_model(&named, false).contains("no place was named"));
        assert!(for_model(&named, false).contains("Now (12:00): 3 °C (38°F)"));
    }

    #[test]
    fn a_region_named_like_its_place_is_said_once() {
        let p = |name: &str, region: &str| place_words(&Place { name: name.into(), region: region.into(), country: "Japan".into(), ..Default::default() });
        assert_eq!(p("Tokyo", "Tokyo"), "Tokyo, Japan");
        assert_eq!(p("Osaka", "Ōsaka"), "Osaka, Ōsaka, Japan");
        assert_eq!(p("Kyoto", ""), "Kyoto, Japan");
    }

    #[test]
    fn only_the_place_is_sent() {
        let nowhere = || None;
        let no_home = || None;
        let oshkosh = || Some(crate::location::Here { lat: 44.02, lon: -88.54 });
        assert_eq!(request_body(&json!({ "place": "  Paris, Texas " }), nowhere, no_home), json!({ "place": "Paris, Texas" }));
        assert_eq!(request_body(&json!({ "place": "" }), nowhere, no_home), json!({}));
        assert_eq!(request_body(&json!({ "other": "x" }), nowhere, no_home), json!({}));
        // No place named: where the computer is, when its system says; a named place wins.
        assert_eq!(request_body(&json!({}), oshkosh, no_home), json!({ "lat": 44.02, "lon": -88.54 }));
        assert_eq!(request_body(&json!({ "place": "Paris" }), oshkosh, no_home), json!({ "place": "Paris" }));
    }

    /// The place the person said they live is the weather's when none is named and the system
    /// gives no location; a named place and the system's location still come first.
    #[test]
    fn the_home_place_stands_in_for_no_location() {
        let nowhere = || None;
        let home = || Some("Paris, Texas".to_string());
        assert_eq!(request_body(&json!({}), nowhere, home), json!({ "place": "Paris, Texas" }));
        assert_eq!(request_body(&json!({ "place": "Chicago" }), nowhere, home), json!({ "place": "Chicago" }));
        let here = || Some(crate::location::Here { lat: 44.02, lon: -88.54 });
        assert_eq!(request_body(&json!({}), here, home), json!({ "lat": 44.02, "lon": -88.54 }));
        assert_eq!(request_body(&json!({}), nowhere, || Some("  ".to_string())), json!({}));
    }

    #[test]
    fn the_model_hears_where_an_unnamed_place_came_from() {
        let mut w = sample();
        w.place.from_connection = false;
        w.place.from_computer = true;
        assert!(for_model(&w, true).starts_with("Weather for Chicago, Illinois, United States (no place was named: this is where this computer is"));
        w.place = Place { from_computer: true, time_zone: "America/Chicago".into(), ..Default::default() };
        assert!(for_model(&w, true).starts_with("Weather for this computer's location (no place was named"), "{}", for_model(&w, true));
    }

    #[test]
    fn refusals_say_why() {
        let e = reply(404, r#"{"error":{"code":"place_not_found","message":"Couldn't find a place called Qzx."}}"#).unwrap_err();
        assert_eq!(format!("{e:#}"), "Couldn't find a place called Qzx.");
        let e = reply(422, r#"{"error":{"code":"place_unknown","message":"Couldn't tell where you are. Name a place."}}"#).unwrap_err();
        assert!(format!("{e:#}").contains("Name a place"));
        assert!(reply(429, r#"{"error":{"code":"rate_limited","message":"Please wait."}}"#).is_err_and(|e| !crate::projord::is_out(&e)));
        assert!(reply(502, "{}").is_err());
        assert_eq!(reply(200, &sample_json().to_string()).unwrap().days.len(), 7);
    }
}

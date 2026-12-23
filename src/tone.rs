//! Pano's tone (owner, Dec 23, 2026): how the person wants Pano to talk to them, set by voice and
//! kept, and the moment, which overrides it.
//!
//! - **Tone**: a bare tag from [`TONES`] plus the person's own words ("be funnier"). The main
//!   model changes it with the [`TOOL`] tool; nothing in the router or the prompt decides it from
//!   particular sentences. No tone kept means Pano's default.
//! - **Where it's kept**: `tone.json` here. The Projord account holds the same value as the
//!   Panoram setting `tone` (pa-launch worker/settings.js, `{ value: { tag, words } }`), read and
//!   written through [`value`] and [`apply`] by the account settings sync.
//! - **Moment** ([`moment`]): errors, money, deleted files and safety warnings, worked out by
//!   code from what Panoram knows. [`request_note`] gives the main model both on every request, as
//!   bare data; how it uses them is the model's instruction line `tone_line`
//!   (descriptions/messages, written by the open model through projord-ai `python -m steer write
//!   message tone_line`), empty until approved.

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::sync::Mutex;
use std::time::{Duration, Instant};

/// The tone tool's name.
pub const TOOL: &str = "set_tone";
/// The tool's description is the open model's (`python -m steer write description set_tone`).
pub const UNWRITTEN: &str = "(description not written yet)";

/// The fixed tone tags, the same list as pa-launch shared/tones.js and projord-ai tone/.
pub const TONES: &[&str] = &[
    "playful", "dry", "serious", "warm", "gentle", "blunt", "formal", "casual", "calm", "enthusiastic", "concise", "detailed",
    "encouraging",
];
/// Back to Pano's default: the tool's tag for clearing the tone.
pub const DEFAULT: &str = "default";
/// Longest words kept, in characters (pa-launch `TONE_WORDS_MAX`).
pub const WORDS_MAX: usize = 300;

/// The tone kept for this person.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Tone {
    pub tag: String,
    /// The person's own words when they set it.
    #[serde(default)]
    pub words: String,
}

/// A moment that overrides the tone.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Moment {
    Error,
    Money,
    Deleted,
    Safety,
}

impl Moment {
    pub fn tag(self) -> &'static str {
        match self {
            Moment::Error => "error",
            Moment::Money => "money",
            Moment::Deleted => "deleted",
            Moment::Safety => "safety",
        }
    }
}

/// How long a noted moment lasts.
const MOMENT_LASTS: Duration = Duration::from_secs(120);

static KEPT: Mutex<Option<Option<Tone>>> = Mutex::new(None);
static NOTED: Mutex<Option<(Moment, Instant)>> = Mutex::new(None);
/// The last moment given to the main model, for the Training Program's record of the reply.
static LAST_MOMENT: Mutex<Option<(Option<&'static str>, Instant)>> = Mutex::new(None);

fn path() -> std::path::PathBuf {
    crate::config::app_dir().join("tone.json")
}

fn with<T>(f: impl FnOnce(&mut Option<Tone>) -> T) -> T {
    let mut g = KEPT.lock().unwrap_or_else(|e| e.into_inner());
    let kept = g.get_or_insert_with(|| std::fs::read_to_string(path()).ok().and_then(|t| serde_json::from_str(&t).ok()));
    f(kept)
}

fn save(t: &Option<Tone>) {
    match t {
        Some(t) => {
            if let Ok(text) = serde_json::to_string(t) {
                let _ = std::fs::write(path(), text);
            }
        }
        None => {
            let _ = std::fs::remove_file(path());
        }
    }
}

/// The tone kept, if any.
pub fn current() -> Option<Tone> {
    with(|t| t.clone())
}

/// The tag kept, if any.
pub fn current_tag() -> Option<String> {
    current().map(|t| t.tag)
}

/// A tone from a tag and words, or None for the default. Err for a tag not in [`TONES`].
pub fn parse(tag: &str, words: &str) -> Result<Option<Tone>, String> {
    let tag = tag.trim().to_lowercase();
    if tag == DEFAULT || tag.is_empty() {
        return Ok(None);
    }
    if !TONES.contains(&tag.as_str()) {
        return Err(format!("unknown tone {tag:?}; tones: {}, or {DEFAULT}", TONES.join(", ")));
    }
    Ok(Some(Tone { tag, words: words.trim().chars().take(WORDS_MAX).collect() }))
}

/// Keeps `tone` (None: Pano's default). The account settings sync sees the change.
pub fn set(tone: Option<Tone>) {
    with(|t| {
        *t = tone;
        save(t);
    });
}

/// The tone tool: `{tag, words}`. Returns what's kept now, for the model.
pub fn run(input: &Value) -> Result<String, String> {
    let tone = parse(input["tag"].as_str().unwrap_or(""), input["words"].as_str().unwrap_or(""))?;
    set(tone.clone());
    crate::tester::said::tone_set(crate::tester::said::last(), tone.as_ref().map_or(DEFAULT, |t| t.tag.as_str()));
    Ok(value_of(&tone).to_string())
}

pub fn schema() -> Value {
    let mut tags: Vec<&str> = TONES.to_vec();
    tags.push(DEFAULT);
    json!({
        "type": "object",
        "properties": {
            "tag": { "type": "string", "enum": tags },
            "words": { "type": "string" }
        },
        "required": ["tag"]
    })
}

fn value_of(t: &Option<Tone>) -> Value {
    match t {
        Some(t) => json!({ "tag": t.tag, "words": t.words }),
        None => Value::Null,
    }
}

/// The value the account keeps for setting `tone`: `{tag, words}`, or null for the default.
pub fn value() -> Value {
    value_of(&current())
}

/// Puts the account's value for `tone` into effect (null or anything unreadable: the default).
pub fn apply(v: &Value) {
    let tone = parse(v["tag"].as_str().unwrap_or(""), v["words"].as_str().unwrap_or("")).unwrap_or(None);
    set(tone);
}

/// Notes a moment that just happened (a delete for good asked about, a checkout opened).
pub fn note(m: Moment) {
    if let Ok(mut n) = NOTED.lock() {
        *n = Some((m, Instant::now()));
    }
}

/// The moment now, if any: a safety warning up, a money program or site in front, a moment noted
/// in the last two minutes, or a task that ended in an error in the last two minutes.
pub fn moment(front_window: &str) -> Option<Moment> {
    let noted = NOTED.lock().ok().and_then(|n| *n).filter(|(_, at)| at.elapsed() < MOMENT_LASTS).map(|(m, _)| m);
    let now = chrono::Utc::now().timestamp_millis();
    let failed = crate::actor::tasks_between(now - MOMENT_LASTS.as_millis() as i64, now)
        .iter()
        .rev()
        .find(|t| t.outcome.is_some())
        .is_some_and(|t| t.outcome.as_deref() == Some("error"));
    pick(crate::stop_signs::threat_active(), money_in_front(front_window), noted, failed)
}

/// Which moment wins when several apply: safety, then deleted, money, error.
fn pick(threat: bool, money: bool, noted: Option<Moment>, failed: bool) -> Option<Moment> {
    if threat {
        return Some(Moment::Safety);
    }
    if noted == Some(Moment::Deleted) {
        return noted;
    }
    if money {
        return Some(Moment::Money);
    }
    noted.or(failed.then_some(Moment::Error))
}

/// A bank, payment or shop-checkout window in front (the Training Program's own list).
fn money_in_front(front_window: &str) -> bool {
    crate::tester::censor::place_of_title(front_window) == Some(crate::tester::censor::Place::Bank)
}

/// The main model's note: the tone kept and the moment, as bare data, with the instruction line
/// once the open model's is approved. Empty when there's neither.
pub fn request_note(front_window: &str) -> String {
    let moment = moment(front_window).map(Moment::tag);
    if let Ok(mut l) = LAST_MOMENT.lock() {
        *l = Some((moment, Instant::now()));
    }
    note_for(current().as_ref(), moment, crate::descriptions::message("tone_line").as_deref())
}

fn note_for(tone: Option<&Tone>, moment: Option<&str>, line: Option<&str>) -> String {
    let mut out = String::new();
    if let Some(t) = tone {
        let words = t.words.replace(['<', '>'], "");
        out.push_str(&format!("<tone tag=\"{}\">{words}</tone>\n", t.tag));
    }
    if let Some(m) = moment {
        out.push_str(&format!("<moment>{m}</moment>\n"));
    }
    if let (false, Some(line)) = (out.is_empty(), line) {
        out.push_str(line.trim());
        out.push('\n');
    }
    out
}

/// The moment last given to the main model, within the last two minutes (for the Training
/// Program's record of its reply).
pub fn last_moment() -> Option<&'static str> {
    LAST_MOMENT.lock().ok().and_then(|l| *l).filter(|(_, at)| at.elapsed() < MOMENT_LASTS).and_then(|(m, _)| m)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tags_parse() {
        assert_eq!(parse("Playful", " be funnier ").unwrap(), Some(Tone { tag: "playful".into(), words: "be funnier".into() }));
        assert_eq!(parse("default", "just normal").unwrap(), None);
        assert!(parse("sarcastic-ish", "").is_err());
        let long = "a".repeat(WORDS_MAX + 50);
        assert_eq!(parse("blunt", &long).unwrap().unwrap().words.chars().count(), WORDS_MAX);
    }

    #[test]
    fn schema_lists_every_tone_and_default() {
        let s = schema();
        let tags = s["properties"]["tag"]["enum"].as_array().unwrap();
        assert_eq!(tags.len(), TONES.len() + 1);
        assert!(tags.iter().any(|t| t == DEFAULT));
    }

    #[test]
    fn account_value_round_trips() {
        let t = Some(Tone { tag: "warm".into(), words: "talk to me gently".into() });
        let v = value_of(&t);
        assert_eq!(parse(v["tag"].as_str().unwrap(), v["words"].as_str().unwrap()).unwrap(), t);
        assert_eq!(value_of(&None), Value::Null);
    }

    #[test]
    fn moments_rank() {
        assert_eq!(pick(true, true, Some(Moment::Deleted), true), Some(Moment::Safety));
        assert_eq!(pick(false, true, Some(Moment::Deleted), true), Some(Moment::Deleted));
        assert_eq!(pick(false, true, None, true), Some(Moment::Money));
        assert_eq!(pick(false, false, None, true), Some(Moment::Error));
        assert_eq!(pick(false, false, None, false), None);
    }

    #[test]
    fn note_is_bare_data() {
        let t = Tone { tag: "playful".into(), words: "be <funnier>".into() };
        assert_eq!(note_for(Some(&t), Some("error"), None), "<tone tag=\"playful\">be funnier</tone>\n<moment>error</moment>\n");
        assert_eq!(note_for(None, None, Some("line")), "");
        assert!(note_for(None, Some("money"), Some("line")).ends_with("line\n"));
    }
}

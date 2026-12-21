//! Setup understood by Pano's setup model (owner, Dec 21, 2026): a small part of Projord AI that
//! runs on this computer (setup_model.rs), so it works offline and before the terms, and nothing
//! said during setup leaves the computer. Setup's steps are its tools; it picks one, and the setup
//! steps in engine.rs carry it out as they would a set phrase. It's the same Pano, only more
//! hesitant: when it isn't sure, Pano asks before acting.
//!
//! Its job is narrow: getting the person set up with an AI other than itself (Projord's AI, their
//! own key, or a model on this computer). It doesn't talk freely. Questions about the choices and
//! about Panoram get answers Projord wrote ([`answer_line`]); anything else is declined briefly and
//! setup goes on ([`OFF_TOPIC`]). Every line Pano says is written here or in connect.rs, never by
//! the model.
//!
//! When the setup model isn't there or can't load (no approved version yet, an old computer), or
//! doesn't answer in time, [`understand`] gives None and setup uses its set phrases and the sorter
//! (understand.rs), as before.

use crate::config::Provider;
use serde_json::{json, Value};
use std::collections::VecDeque;
use std::sync::Mutex;
use std::time::{Duration, Instant};

/// Where setup is, for the tools that fit it.
#[derive(Clone, Debug, PartialEq)]
pub enum Step {
    /// Signing in to Projord, or their own AI.
    Choice,
    /// Their own AI: which service's key, or this computer.
    Own,
    /// A service's key page is open; waiting for the key to be copied.
    Key(Provider),
    /// Asked whether to download the free model.
    FreeModel,
    /// The free model is downloading.
    Downloading,
    /// Projord's sign-in page is open; waiting for the account.
    SignIn,
    /// What to call them, or checking the name given (`Some`).
    Name(Option<String>),
}

/// A question about the choices or Panoram, answered with a line Projord wrote.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Topic {
    ProjordAi,
    Keys,
    ThisComputer,
    WhichIsBest,
    Cost,
    Privacy,
    WhatPanoDoes,
}

const TOPICS: &[(&str, Topic)] = &[
    ("projord_ai", Topic::ProjordAi),
    ("keys", Topic::Keys),
    ("this_computer", Topic::ThisComputer),
    ("which_is_best", Topic::WhichIsBest),
    ("cost", Topic::Cost),
    ("privacy", Topic::Privacy),
    ("what_pano_does", Topic::WhatPanoDoes),
];

/// What Pano understood: one of setup's tools.
#[derive(Clone, Debug, PartialEq)]
pub enum Tool {
    SignIn,
    Service(Provider),
    OwnAi,
    /// A model on this computer, with what they called it, if they did ("the Gemma one").
    ThisComputer(Option<String>),
    /// Yes or no to downloading the free model.
    FreeModel(bool),
    KeyCopied,
    /// Back to the first choice.
    Choices,
    Cancel,
    /// "Later": setup pauses, Pano turns off, and it picks up here next time.
    PauseSetup,
    PageAgain,
    SignedIn,
    Name(String),
    Yes,
    No,
    SkipName,
    /// One of Pano's own controls, as its phrase (engine.rs `base_command`).
    Control(String),
    /// A question about the choices or Panoram.
    Answer(Topic),
    /// Asked for something Pano can do only once an AI is connected.
    OffTopic,
    /// Not said to Pano.
    Nothing,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Meant {
    pub tool: Tool,
    /// False when Pano isn't sure: a tool that does something is asked about first.
    pub sure: bool,
    /// The question to ask before acting, or the answer to a question ([`Tool::Answer`],
    /// [`Tool::OffTopic`]). Always a line written here, never the model's own words.
    pub say: String,
}

impl Meant {
    /// Whether the tool does something that's asked about first when Pano isn't sure: opening a
    /// page, starting a download, reading the clipboard, leaving a step or turning off.
    pub fn acts(&self) -> bool {
        matches!(
            self.tool,
            Tool::SignIn | Tool::Service(_) | Tool::ThisComputer(_) | Tool::FreeModel(true) | Tool::KeyCopied | Tool::Cancel | Tool::PauseSetup | Tool::PageAgain
        ) || matches!(&self.tool, Tool::Control(p) if crate::router::is_turn_off_in_setup(p))
    }
}

/// Pano's own controls during setup, as their phrases (a subset of router.rs `CONTROLS`, the
/// ones engine.rs `base_command` does), with "stop listening" for turning off.
const CONTROLS: &[&str] = &[
    "pano you're in the way",
    "pano move to the PLACE",
    "pano clear",
    "turn off voice replies",
    "turn on voice replies",
    "switch to the voice VOICE",
    "talk like an old computer",
    "talk normally",
    "stop listening",
];

// --- Lines Pano says ----------------------------------------------------------------------------

/// The answer to a question about the choices or Panoram. Drafts for the owner's review: Projord's
/// AI may come first and be suggested, and every choice is stated honestly, with no pressure.
pub fn answer_line(t: Topic) -> String {
    match t {
        Topic::ProjordAi => "With Projord's AI, you just sign in. There's no key to make, and I pick a good model for each request. The Free plan has some use every day, and paid plans have more.".into(),
        Topic::Keys => crate::connect::ABOUT_KEYS.into(),
        Topic::ThisComputer => crate::connect::ABOUT_LOCAL.into(),
        Topic::WhichIsBest => "Signing in to Projord is the easiest, so it's what I'd suggest. Your own key works just as well if you'd rather pay a service directly, and a model on this computer keeps everything here, though it's slower.".into(),
        Topic::Cost => "Projord's AI has a Free plan with some use every day, and paid plans for more. With your own key, you pay that service for what I use, usually a few cents at a time. A model on this computer is free.".into(),
        Topic::Privacy => "What you say becomes text on this computer. Once an AI is connected, that text and pictures of your screen go to the AI you pick. Until then, what you say stays here.".into(),
        Topic::WhatPanoDoes => "Once an AI is connected, I can use this computer for you when you ask: open programs and pages, click, type, and answer questions.".into(),
    }
}

/// Said to anything Pano can do only once an AI is connected; setup's next line follows.
pub const OFF_TOPIC: &str = "I can help with that once an AI is connected.";

/// The question asked before a tool Pano isn't sure of.
fn question(tool: &Tool, step: &Step) -> String {
    match tool {
        Tool::SignIn => "Should I open Projord's sign-in page?".into(),
        Tool::Service(p) => format!("Should I open {}'s page for a key?", crate::connect::name(*p)),
        Tool::ThisComputer(_) => "Should I use a model on this computer?".into(),
        Tool::FreeModel(true) => "Should I download the free model?".into(),
        Tool::KeyCopied => "Have you copied your key?".into(),
        Tool::Cancel if matches!(step, Step::Downloading) => "Should I stop the download?".into(),
        Tool::Cancel if matches!(step, Step::SignIn) => "Should I stop signing in?".into(),
        Tool::Cancel => "Should I stop here?".into(),
        Tool::PageAgain => "Should I open the sign-in page again?".into(),
        Tool::PauseSetup => "Should we finish setting up another time?".into(),
        Tool::Control(_) => "Should I turn off?".into(),
        _ => String::new(),
    }
}

/// What they called the model on this computer, from the last time the setup model heard one
/// ("it's the Gemma one"), for finding it (local.rs). Taken once.
static LOCAL_HINT: Mutex<Option<String>> = Mutex::new(None);

// For local.rs `discover(hint)` (the local-discovery branch), which reads it when looking.
#[allow(dead_code)]
pub fn take_local_hint() -> Option<String> {
    LOCAL_HINT.lock().ok().and_then(|mut h| h.take())
}

/// Where setup paused ("later"), for picking up there the next time Pano is turned on. In memory:
/// Panoram keeps running in the tray when Pano turns off.
static PAUSED_AT: Mutex<Option<Step>> = Mutex::new(None);

pub fn pause_at(step: Step) {
    if let Ok(mut p) = PAUSED_AT.lock() {
        *p = Some(step);
    }
}

/// Where setup paused, taken once.
pub fn take_paused() -> Option<Step> {
    PAUSED_AT.lock().ok().and_then(|mut p| p.take())
}

// --- The request -------------------------------------------------------------------------------

/// The instructions, the same at every step so the server keeps them read between requests.
const SYSTEM: &str = r#"You understand what people say while they set up Panoram, a voice assistant app for the computer. Its assistant is called Pano. Setup gets them connected to an AI: signing in to Projord's AI, their own key from Anthropic, OpenAI, Google Gemini or OpenRouter, or a model on this computer.
The microphone is always on, so you also hear other people, videos and thinking out loud. The words come from speech recognition and may be misheard: "open router" or "open rider" is OpenRouter, "antheropic" or "anthropics" is Anthropic, "clod" or "cloud" is Claude (Anthropic), "chat gpt" is OpenAI, "pro george" or "progord" is Projord, "panno" or "piano" is Pano.

Pick the one tool that does what the person wants now, from the tools allowed at this step. They can change their mind at any step ("actually, can we do anthropic" is the service tool with anthropic).
Tools:
- sign_in: sign in to Projord's AI.
- own_ai: hear the choices for their own AI.
- service (anthropic, openai, gemini or openrouter): use their own key from that service.
- this_computer (the model's name if they said one, such as "gemma" or "llama", otherwise ""): use a model on this computer (one they already have, Ollama, LM Studio, or the free model).
- choices: go back to the first choice.
- key_copied: they've copied their key.
- free_model (yes or no): their answer to downloading the free model.
- cancel: stop what's happening (the download, signing in, or getting a key).
- pause_setup: they want to finish setting up later ("skip", "later", "not now").
- page_again: open the sign-in page again.
- signed_in: they say they've signed in.
- name (the name): what they'd like to be called.
- yes / no: whether the name Pano checked is right.
- skip_name: they'd rather not give a name.
- control (a phrase): one of Pano's own controls. "pano you're in the way" moves Pano aside (any way of asking it to move or that it's blocking something); "pano move to the PLACE" with a corner or side; "pano clear" hides Pano's message; "turn off voice replies" / "turn on voice replies"; "switch to the voice VOICE"; "talk like an old computer"; "talk normally"; "stop listening" turns Pano off.
- answer (projord_ai, keys, this_computer, which_is_best, cost, privacy or what_pano_does): a question about the choices or about Panoram.
- off_topic: asks Pano to do something else (open an app, look something up, chat), which waits until an AI is connected.
- nothing: not said to Pano.

"sure" is true only when it's clear what they want and that it's said to Pano. Otherwise false.
Answer with JSON only: {"tool": ..., "value": ..., "sure": ...}. "value" is "" for tools without one."#;

/// The tools allowed at each step, by name.
fn tools(step: &Step) -> Vec<&'static str> {
    let mut t = Vec::new();
    if matches!(step, Step::Choice | Step::Own | Step::Key(_) | Step::FreeModel | Step::Downloading) {
        t.extend(["sign_in", "own_ai", "service", "this_computer", "choices"]);
    }
    if matches!(step, Step::Choice | Step::Own | Step::Key(_)) {
        t.push("pause_setup");
    }
    match step {
        Step::Key(_) => t.extend(["key_copied", "cancel"]),
        Step::FreeModel => t.push("free_model"),
        Step::Downloading => t.push("cancel"),
        Step::SignIn => t.extend(["page_again", "signed_in", "cancel"]),
        Step::Name(None) => t.extend(["name", "skip_name"]),
        Step::Name(Some(_)) => t.extend(["yes", "no", "name", "skip_name"]),
        _ => {}
    }
    t.extend(["control", "answer", "off_topic", "nothing"]);
    t
}

fn step_line(step: &Step) -> String {
    match step {
        Step::Choice => "Pano asked: sign in to Projord, or connect their own AI?".into(),
        Step::Own => "Pano asked which: a key from Anthropic, OpenAI, Google Gemini or OpenRouter, or a model on this computer.".into(),
        Step::Key(p) => format!("{}'s page for making a key is open; Pano is waiting for the key to be copied.", crate::connect::name(*p)),
        Step::FreeModel => "Pano asked whether to download the free model.".into(),
        Step::Downloading => "The free model is downloading.".into(),
        Step::SignIn => "Projord's sign-in page is open; Pano is waiting for them to sign in.".into(),
        Step::Name(None) => "Pano asked what to call them.".into(),
        Step::Name(Some(n)) => format!("Pano asked: \"Should I call you {n}?\""),
    }
}

fn prompt(step: &Step, recent: &[String], heard: &str) -> String {
    let mut user = String::new();
    if !recent.is_empty() {
        user.push_str("Earlier:\n");
        for r in recent {
            user.push_str(&format!("{r}\n"));
        }
    }
    user.push_str(&format!("Step: {}\nTools allowed: {}\nHeard: {heard}", step_line(step), tools(step).join(", ")));
    user
}

/// The answer's shape at this step: only its tools, each with the values it takes, so a small
/// model can't answer outside them (llama.cpp turns this into a grammar).
fn schema(step: &Step) -> Value {
    let words = |list: &[&str]| json!({ "enum": list });
    let services = ["anthropic", "openai", "gemini", "openrouter"];
    let topics: Vec<&str> = TOPICS.iter().map(|(n, _)| *n).collect();
    let fixed: Vec<&str> = CONTROLS.iter().copied().filter(|c| !c.contains(char::is_uppercase)).collect();
    let options: Vec<Value> = tools(step)
        .into_iter()
        .map(|name| {
            let value = match name {
                "service" => words(&services),
                "free_model" => words(&["yes", "no"]),
                "answer" => words(&topics),
                "name" => json!({ "type": "string", "minLength": 1, "maxLength": 40 }),
                "this_computer" => json!({ "type": "string", "maxLength": 30 }),
                "control" => json!({ "anyOf": [
                    { "enum": fixed },
                    { "type": "string", "pattern": "^pano move to the [a-z ]{3,20}$" },
                    { "type": "string", "pattern": "^switch to the voice [a-z ]{3,30}$" },
                ] }),
                _ => json!({ "const": "" }),
            };
            json!({
                "type": "object",
                "properties": { "tool": { "const": name }, "value": value, "sure": { "type": "boolean" } },
                "required": ["tool", "value", "sure"],
                "additionalProperties": false,
            })
        })
        .collect();
    json!({ "anyOf": options })
}

/// Reads the model's answer, keeping only a tool that fits the step.
fn parse(reply: &str, step: &Step) -> Option<Meant> {
    let v = crate::llm::extract_json_object(reply)?;
    let name = v["tool"].as_str()?.trim().to_lowercase();
    if !tools(step).contains(&name.as_str()) {
        return None;
    }
    let value = v["value"].as_str().unwrap_or("").trim().to_string();
    let sure = v["sure"].as_bool().unwrap_or(v["sure"].as_str() == Some("true"));
    let tool = match name.as_str() {
        "sign_in" => Tool::SignIn,
        "own_ai" => Tool::OwnAi,
        "service" => Tool::Service(match value.to_lowercase().replace([' ', '-'], "").as_str() {
            "anthropic" | "claude" => Provider::Anthropic,
            "openai" | "chatgpt" => Provider::OpenAI,
            "gemini" | "google" | "googlegemini" => Provider::Gemini,
            "openrouter" => Provider::OpenRouter,
            _ => return None,
        }),
        "this_computer" => {
            let hint: String = value.to_lowercase().chars().filter(|c| c.is_alphanumeric() || matches!(c, ' ' | '.' | '-')).collect();
            let hint = hint.trim();
            // Words that only mean "a model here" aren't a name.
            let generic = ["", "local", "this computer", "my computer", "free", "the free model", "a model", "model", "offline"];
            Tool::ThisComputer((!generic.contains(&hint)).then(|| hint.to_string()))
        }
        "choices" => Tool::Choices,
        "key_copied" => Tool::KeyCopied,
        "free_model" => Tool::FreeModel(match value.to_lowercase().as_str() {
            "yes" => true,
            "no" => false,
            _ => return None,
        }),
        "cancel" => Tool::Cancel,
        "pause_setup" => Tool::PauseSetup,
        "page_again" => Tool::PageAgain,
        "signed_in" => Tool::SignedIn,
        "name" => Tool::Name(crate::profile::clean(&value)?),
        "yes" => Tool::Yes,
        "no" => Tool::No,
        "skip_name" => Tool::SkipName,
        "control" => {
            let phrase = value.replace(',', "").trim_end_matches(['.', '!', '?']).trim().to_lowercase().replace('\u{2019}', "'");
            if !is_control(&phrase) {
                return None;
            }
            Tool::Control(phrase)
        }
        "answer" => Tool::Answer(TOPICS.iter().find(|(n, _)| *n == value)?.1),
        "off_topic" => Tool::OffTopic,
        _ => Tool::Nothing,
    };
    let say = match &tool {
        Tool::Answer(t) => answer_line(*t),
        Tool::OffTopic => OFF_TOPIC.into(),
        t => question(t, step),
    };
    Some(Meant { tool, sure, say })
}

// --- The conversation so far ------------------------------------------------------------------

/// Setup's recent lines, in memory only, for follow-ups ("can we actually do that one?").
static RECENT: Mutex<VecDeque<(Instant, String)>> = Mutex::new(VecDeque::new());
const RECENT_MAX: usize = 6;
const RECENT_FOR: Duration = Duration::from_secs(600);

fn remember(line: String) {
    if let Ok(mut r) = RECENT.lock() {
        r.push_back((Instant::now(), line));
        while r.len() > RECENT_MAX {
            r.pop_front();
        }
    }
}

/// A line Pano said during setup, for the conversation.
pub fn pano_said(line: &str) {
    remember(format!("Pano: {line}"));
}

fn recent() -> Vec<String> {
    RECENT.lock().map(|r| r.iter().filter(|(t, _)| t.elapsed() < RECENT_FOR).map(|(_, l)| l.clone()).collect()).unwrap_or_default()
}

// --- Asking the setup model --------------------------------------------------------------------

/// After the setup model didn't answer in time: set phrases for a while.
static DOWN_UNTIL: Mutex<Option<Instant>> = Mutex::new(None);
const DOWN_FOR: Duration = Duration::from_secs(30);
/// How long to wait for an answer before the set phrases take over.
const WAIT: Duration = Duration::from_secs(5);
/// Enough for the longest answer (a name and a control phrase).
const MAX_TOKENS: u32 = 48;

/// Asks the setup model once, right after it starts, so the instructions are already read when
/// the first thing is said.
pub fn warm() {
    if let Some(s) = crate::setup_model::settings() {
        let step = Step::Choice;
        let _ = crate::llm::complete_json(&s, &s.router_model, SYSTEM, &prompt(&step, &[], "hello"), &schema(&step), MAX_TOKENS);
    }
}

/// What was meant by `heard` at `step`, from the setup model, or None when it isn't running or
/// didn't answer in time: the caller then uses its set phrases and the sorter. Blocks for at most
/// [`WAIT`].
pub fn understand(step: &Step, heard: &str) -> Option<Meant> {
    let recent = recent();
    remember(format!("User: {heard}"));
    if DOWN_UNTIL.lock().ok().and_then(|d| *d).is_some_and(|t| Instant::now() < t) {
        return None;
    }
    let settings = crate::setup_model::settings()?;
    let (user, shape, step_now) = (prompt(step, &recent, heard), schema(step), step.clone());
    let (tx, rx) = crossbeam_channel::bounded(1);
    let _ = std::thread::Builder::new().name("setup ai".into()).spawn(move || {
        let _ = tx.send(crate::llm::complete_json(&settings, &settings.router_model, SYSTEM, &user, &shape, MAX_TOKENS));
    });
    let reply = match rx.recv_timeout(WAIT) {
        Ok(Ok(reply)) => reply,
        Ok(Err(e)) => {
            crate::logs::append("setup", &format!("the setup model didn't answer ({e:#}); set phrases for now"));
            down();
            return None;
        }
        Err(_) => {
            crate::logs::append("setup", "the setup model took too long; set phrases for now");
            down();
            return None;
        }
    };
    let meant = parse(&reply, &step_now);
    match &meant {
        None => crate::logs::append("setup", "the setup model gave no usable answer; set phrases this time"),
        Some(Meant { tool: Tool::ThisComputer(hint), .. }) => {
            if let Ok(mut h) = LOCAL_HINT.lock() {
                *h = hint.clone();
            }
        }
        _ => {}
    }
    meant
}

fn down() {
    if let Ok(mut d) = DOWN_UNTIL.lock() {
        *d = Some(Instant::now() + DOWN_FOR);
    }
}

/// Whether `phrase` is one of [`CONTROLS`], with its word in capitals filled in.
fn is_control(phrase: &str) -> bool {
    CONTROLS.iter().any(|c| {
        let fixed: Vec<&str> = c.split_whitespace().take_while(|w| w.chars().all(|ch| !ch.is_uppercase())).collect();
        !fixed.is_empty() && phrase.starts_with(&fixed.join(" ")) && (c.contains(char::is_uppercase) || phrase == *c)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_the_tool_that_fits_the_step() {
        let m = parse(r#"{"tool": "service", "value": "anthropic", "sure": true}"#, &Step::Key(Provider::OpenRouter)).unwrap();
        assert_eq!(m.tool, Tool::Service(Provider::Anthropic));
        assert!(m.sure && m.acts());
        assert_eq!(m.say, "Should I open Anthropic's page for a key?");
        // Moving out of the way, during any step.
        let m = parse(r#"{"tool":"control","value":"Pano you're in the way.","sure":true}"#, &Step::Key(Provider::OpenRouter)).unwrap();
        assert_eq!(m.tool, Tool::Control("pano you're in the way".into()));
        assert!(!m.acts());
        // A tool from another step isn't taken.
        assert_eq!(parse(r#"{"tool":"key_copied","value":"","sure":true}"#, &Step::Choice), None);
        assert_eq!(parse(r#"{"tool":"yes","value":"","sure":true}"#, &Step::Name(None)), None);
        // An unsure action is asked about first, with a question written here.
        let m = parse(r#"{"tool":"sign_in","value":"","sure":false}"#, &Step::Choice).unwrap();
        assert!(!m.sure && m.acts());
        assert_eq!(m.say, "Should I open Projord's sign-in page?");
        // A model on this computer, with or without its name.
        let m = parse(r#"{"tool":"this_computer","value":"Gemma","sure":true}"#, &Step::Own).unwrap();
        assert_eq!(m.tool, Tool::ThisComputer(Some("gemma".into())));
        let m = parse(r#"{"tool":"this_computer","value":"local","sure":true}"#, &Step::Own).unwrap();
        assert_eq!(m.tool, Tool::ThisComputer(None));
        // Answers and declines are Projord's lines, never the model's.
        let m = parse(r#"{"tool":"answer","value":"keys","sure":false}"#, &Step::Own).unwrap();
        assert_eq!((m.tool, m.say.as_str()), (Tool::Answer(Topic::Keys), crate::connect::ABOUT_KEYS));
        let m = parse(r#"{"tool":"off_topic","value":"","sure":true}"#, &Step::Own).unwrap();
        assert_eq!(m.say, OFF_TOPIC);
        // An unknown topic or service, a name that isn't one, and no JSON are nothing usable.
        assert_eq!(parse(r#"{"tool":"answer","value":"weather","sure":true}"#, &Step::Own), None);
        assert_eq!(parse(r#"{"tool":"service","value":"mistral","sure":true}"#, &Step::Own), None);
        assert_eq!(parse(r#"{"tool":"name","value":"<script>","sure":true}"#, &Step::Name(None)), None);
        assert_eq!(parse("I think they want Anthropic.", &Step::Own), None);
        let m = parse(r#"{"tool":"name","value":"jordan","sure":true}"#, &Step::Name(Some("Jordy".into()))).unwrap();
        assert_eq!(m.tool, Tool::Name("Jordan".into()));
        // Turning off is asked about when unsure.
        let m = parse(r#"{"tool":"control","value":"stop listening","sure":false}"#, &Step::Own).unwrap();
        assert!(m.acts());
        assert_eq!(parse(r#"{"tool":"control","value":"stop listening to music","sure":true}"#, &Step::Own), None);
    }

    #[test]
    fn each_step_has_its_tools_and_the_controls() {
        assert!(tools(&Step::Key(Provider::Anthropic)).contains(&"key_copied"));
        assert!(tools(&Step::SignIn).contains(&"page_again") && !tools(&Step::SignIn).contains(&"service"));
        assert!(tools(&Step::Name(Some("Sam".into()))).contains(&"yes"));
        for s in [Step::Choice, Step::Own, Step::FreeModel, Step::Downloading, Step::SignIn, Step::Name(None)] {
            for t in ["control", "answer", "off_topic", "nothing"] {
                assert!(tools(&s).contains(&t));
            }
            // The schema offers exactly the step's tools.
            assert_eq!(schema(&s)["anyOf"].as_array().unwrap().len(), tools(&s).len());
        }
        // Every tool is described in the instructions.
        for t in tools(&Step::Choice).into_iter().chain(tools(&Step::SignIn)).chain(tools(&Step::Name(Some("A".into())))).chain(["key_copied", "free_model"]) {
            assert!(SYSTEM.contains(&format!("- {t}")) || SYSTEM.contains(&format!("/ {t}:")), "{t}");
        }
        // Every control is one engine.rs does without an AI.
        for c in CONTROLS {
            let filled = c.replace("PLACE", "bottom right").replace("VOICE", "Fenrir");
            assert!(
                crate::router::bar_command(&filled, true).is_some()
                    || crate::router::voice_toggle(&filled).is_some()
                    || crate::voices::asks_switch(&filled).is_some()
                    || crate::daisy::asks_old_voice(&filled).is_some()
                    || crate::router::is_turn_off_in_setup(&filled),
                "{filled}"
            );
            assert!(is_control(&filled));
        }
        assert!(!is_control("open chrome"));
    }

    /// "Later" at the AI step pauses setup, through the setup model or the set phrases; the name
    /// step keeps its own skip.
    #[test]
    fn later_pauses_setup_at_the_ai_step() {
        let m = parse(r#"{"tool":"pause_setup","value":"","sure":true}"#, &Step::Own).unwrap();
        assert_eq!(m.tool, Tool::PauseSetup);
        assert!(m.acts());
        assert_eq!(parse(r#"{"tool":"pause_setup","value":"","sure":true}"#, &Step::Name(None)), None);
        assert_eq!(parse(r#"{"tool":"pause_setup","value":"","sure":true}"#, &Step::SignIn), None);
        for said in ["Skip.", "Later.", "Not now.", "I'll do it later.", "Can we do this another time?", "skip this for now"] {
            assert!(crate::connect::wants_pause(said), "{said}");
            assert_eq!(without_model(&Step::Choice, said), "pause_setup", "{said}");
        }
        for said in ["Anthropic.", "Sign in to Projord.", "I copied it."] {
            assert!(!crate::connect::wants_pause(said), "{said}");
        }
        pause_at(Step::Key(Provider::Gemini));
        assert_eq!(take_paused(), Some(Step::Key(Provider::Gemini)));
        assert_eq!(take_paused(), None);
    }

    #[test]
    fn the_prompt_has_the_step_and_what_was_said() {
        let p = prompt(&Step::Key(Provider::OpenRouter), &["Pano: I've opened OpenRouter's page.".into()], "can we actually do anthropic");
        assert!(p.contains("OpenRouter's page for making a key is open") && p.ends_with("Heard: can we actually do anthropic"));
        assert!(p.contains("key_copied") && p.contains("Pano: I've opened"));
    }

    /// Every answer states each choice honestly and none tells the person what to say.
    #[test]
    fn answers_are_plain() {
        for (_, t) in TOPICS {
            let a = answer_line(*t);
            assert!(!a.contains('"') && !a.contains('\u{201c}'), "{a}");
        }
        for t in [Topic::WhichIsBest, Topic::Cost] {
            let a = answer_line(t);
            assert!(a.contains("Projord") && a.contains("key") && a.contains("this computer"), "{a}");
        }
    }

    // --- Evaluation -----------------------------------------------------------------------------

    fn eval_step(s: &str) -> Step {
        match s {
            "choice" => Step::Choice,
            "own" => Step::Own,
            "free_model" => Step::FreeModel,
            "downloading" => Step::Downloading,
            "sign_in" => Step::SignIn,
            "name" => Step::Name(None),
            s if s.starts_with("name:") => Step::Name(Some(s[5..].to_string())),
            s if s.starts_with("key:") => Step::Key(match &s[4..] {
                "anthropic" => Provider::Anthropic,
                "openai" => Provider::OpenAI,
                "gemini" => Provider::Gemini,
                _ => Provider::OpenRouter,
            }),
            other => panic!("unknown step {other}"),
        }
    }

    /// A tool as the eval file writes it ("service:anthropic", "control:move").
    fn label(t: &Tool) -> String {
        match t {
            Tool::SignIn => "sign_in".into(),
            Tool::Service(p) => format!("service:{}", match p {
                Provider::Anthropic => "anthropic",
                Provider::OpenAI => "openai",
                Provider::Gemini => "gemini",
                _ => "openrouter",
            }),
            Tool::OwnAi => "own_ai".into(),
            Tool::ThisComputer(_) => "this_computer".into(),
            Tool::FreeModel(y) => format!("free_model:{}", if *y { "yes" } else { "no" }),
            Tool::KeyCopied => "key_copied".into(),
            Tool::Choices => "choices".into(),
            Tool::Cancel => "cancel".into(),
            Tool::PauseSetup => "pause_setup".into(),
            Tool::PageAgain => "page_again".into(),
            Tool::SignedIn => "signed_in".into(),
            Tool::Name(n) => format!("name:{}", n.to_lowercase()),
            Tool::Yes => "yes".into(),
            Tool::No => "no".into(),
            Tool::SkipName => "skip_name".into(),
            // Only which control: moving and placing count as one, as do the voice changes.
            Tool::Control(p) if p.starts_with("pano move") || p.starts_with("pano you're") => "control:move".into(),
            Tool::Control(p) if p.starts_with("switch to the voice") || p.starts_with("talk ") || p.contains("voice replies") => "control:voice".into(),
            Tool::Control(p) => format!("control:{p}"),
            Tool::Answer(t) => format!("answer:{}", TOPICS.iter().find(|(_, x)| x == t).unwrap().0),
            Tool::OffTopic => "off_topic".into(),
            Tool::Nothing => "nothing".into(),
        }
    }

    /// What setup does today without the setup model (set phrases, then the sorter), in the
    /// eval's terms, for comparison.
    fn without_model(step: &Step, text: &str) -> String {
        use crate::profile::Confirm;
        if crate::router::is_turn_off_in_setup(text) {
            return "control:stop listening".into();
        }
        match crate::router::bar_command(text, true) {
            Some(crate::ui_state::BarCommand::Clear) => return "control:pano clear".into(),
            Some(_) => return "control:move".into(),
            None => {}
        }
        if crate::router::voice_toggle(text).is_some() || crate::voices::asks_switch(text).is_some() || crate::daisy::asks_old_voice(text).is_some() {
            return "control:voice".into();
        }
        match step {
            Step::Name(None) if crate::profile::is_skip(text) => "skip_name".into(),
            Step::Name(None) => crate::profile::heard_name(text).map(|n| format!("name:{}", n.to_lowercase())).unwrap_or("nothing".into()),
            Step::Name(Some(n)) => match crate::profile::understood(text, n) {
                None => "skip_name".into(),
                Some(Confirm::Yes) => "yes".into(),
                Some(Confirm::No) => "no".into(),
                Some(Confirm::Instead(m)) => format!("name:{}", m.to_lowercase()),
                Some(Confirm::Unclear) => "nothing".into(),
            },
            Step::SignIn if crate::connect::wants_page_again(text) => "page_again".into(),
            Step::SignIn if crate::connect::says_signed_in(text) => "signed_in".into(),
            Step::SignIn if crate::connect::is_cancel(text) => "cancel".into(),
            Step::SignIn => "nothing".into(),
            Step::Choice | Step::Own | Step::Key(_) if crate::connect::wants_pause(text) => "pause_setup".into(),
            Step::FreeModel if crate::free_model::answer(text).is_some() => format!("free_model:{}", if crate::free_model::answer(text) == Some(true) { "yes" } else { "no" }),
            _ if crate::connect::wants_sign_in(text) => "sign_in".into(),
            _ => match crate::connect::meant(text) {
                Some(s @ ("anthropic" | "openai" | "gemini" | "openrouter")) => format!("service:{s}"),
                Some("local") => "this_computer".into(),
                Some("own_ai") => "own_ai".into(),
                Some("other") => "choices".into(),
                Some("copied") => "key_copied".into(),
                Some("cancel") => "cancel".into(),
                Some("sign_in") => "sign_in".into(),
                Some("ask_key") => "answer:keys".into(),
                Some("ask_local") => "answer:this_computer".into(),
                _ => "nothing".into(),
            },
        }
    }

    /// The eval set (training/setup/eval.jsonl): setup as the set phrases and sorter do it, then,
    /// with `PANORAM_SETUP_MODEL=<a .gguf>`, the setup model. `PANORAM_EVAL_SHOW=1` lists misses.
    ///
    /// `cargo test --profile quick setup_ai::tests::eval -- --ignored --nocapture`
    #[test]
    #[ignore]
    fn eval() {
        let text = std::fs::read_to_string("training/setup/eval.jsonl").unwrap();
        let rows: Vec<Value> = text.lines().filter(|l| !l.trim().is_empty()).map(|l| serde_json::from_str(l).unwrap()).collect();
        let show = std::env::var_os("PANORAM_EVAL_SHOW").is_some();
        let score = |name: &str, get: &dyn Fn(&Step, &str) -> (String, bool, Duration)| {
            let (mut right, mut acted_wrongly, mut asked, mut slowest, mut total) = (0, 0, 0, Duration::ZERO, Duration::ZERO);
            let mut per: std::collections::BTreeMap<String, (u32, u32)> = Default::default();
            for r in &rows {
                let (step, said, want) = (eval_step(r["step"].as_str().unwrap()), r["text"].as_str().unwrap(), r["want"].as_str().unwrap());
                let (got, sure, took) = get(&step, said);
                total += took;
                slowest = slowest.max(took);
                let ok = got == want;
                right += ok as u32;
                // A wrong action taken without asking is the worst miss.
                let acts = matches!(got.split(':').next().unwrap(), "sign_in" | "service" | "this_computer" | "key_copied" | "cancel" | "page_again")
                    || got == "free_model:yes"
                    || got == "control:stop listening";
                if !ok && acts && sure {
                    acted_wrongly += 1;
                }
                if acts && !sure {
                    asked += 1;
                }
                let e = per.entry(r["kind"].as_str().unwrap_or("other").to_string()).or_default();
                e.0 += ok as u32;
                e.1 += 1;
                if show && !ok {
                    println!("  MISS [{}] {said:?}: wanted {want}, got {got}{}", r["step"].as_str().unwrap(), if sure { "" } else { " (asked first)" });
                }
            }
            println!(
                "{name}: {:.1}% right ({right} of {}), wrong actions without asking {acted_wrongly}, asked first {asked}, {:.0} ms average, {:.0} ms slowest",
                100.0 * right as f64 / rows.len() as f64,
                rows.len(),
                total.as_secs_f64() * 1000.0 / rows.len() as f64,
                slowest.as_secs_f64() * 1000.0
            );
            for (k, (a, n)) in per {
                println!("  {k}: {a} of {n}");
            }
        };
        score("set phrases + sorter", &|s, t| {
            let at = Instant::now();
            (without_model(s, t), true, at.elapsed())
        });
        if std::env::var_os("PANORAM_SETUP_MODEL").is_none() {
            println!("(set PANORAM_SETUP_MODEL to a .gguf to score a setup model)");
            return;
        }
        let t = Instant::now();
        crate::setup_model::start(warm);
        while crate::setup_model::loading() {
            std::thread::sleep(Duration::from_millis(100));
        }
        println!("loaded and warmed in {:.1} s", t.elapsed().as_secs_f32());
        assert!(crate::setup_model::settings().is_some(), "the setup model didn't start");
        score("setup model", &|s, t| {
            let c = crate::setup_model::settings().unwrap();
            let at = Instant::now();
            let reply = crate::llm::complete_json(&c, crate::setup_model::ALIAS, SYSTEM, &prompt(s, &[], t), &schema(s), MAX_TOKENS).unwrap_or_else(|e| format!("error {e:#}"));
            let took = at.elapsed();
            match parse(&reply, s) {
                Some(m) => (label(&m.tool), m.sure, took),
                None => (format!("unusable {reply}"), true, took),
            }
        });
        crate::setup_model::stop();
    }
}

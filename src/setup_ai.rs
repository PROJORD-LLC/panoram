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
//! The setup model is the sorter's kind of model, for all of setup (setup_model.rs): in-process,
//! offline, well under a millisecond. Until a version is approved, [`understand`] gives None and setup uses
//! its set phrases and the sorter (understand.rs), as before.
//!
//! Until an AI is connected, Pano does nothing but setup ([`may_act`]).

use crate::config::Provider;
use std::sync::Mutex;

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

#[cfg(test)]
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

/// Said to anything that isn't setup; setup's next step follows, so it's clear what to say. It
/// promises nothing about what comes after setup (owner, Dec 24, 2026: setup "was trying to over
/// promise what's possible before you complete setup").
pub const OFF_TOPIC: &str = "Let's finish setting up first.";

/// How long after saying [`OFF_TOPIC`] anything else unrelated is left unanswered: in a noisy room
/// Pano doesn't keep talking over itself (the step stays on screen).
const OFF_TOPIC_QUIET: std::time::Duration = std::time::Duration::from_secs(30);
static OFF_TOPIC_AT: Mutex<Option<std::time::Instant>> = Mutex::new(None);

/// The line for something said during setup that isn't setup, in the current language, or None
/// when it was said in the last [`OFF_TOPIC_QUIET`] (then nothing is said). Nothing heard is kept
/// or sent.
pub fn off_topic_line() -> Option<String> {
    let mut at = OFF_TOPIC_AT.lock().unwrap_or_else(|e| e.into_inner());
    if at.is_some_and(|t| t.elapsed() < OFF_TOPIC_QUIET) {
        return None;
    }
    *at = Some(std::time::Instant::now());
    Some(crate::lang::tr(OFF_TOPIC).into_owned())
}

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

/// For local.rs `connect_best`, which looks for it first.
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

// --- What was meant ------------------------------------------------------------------------------

/// The labels of the setup model's step heads: setup's tools as the model names them
/// (projord-ai/training/setup/SPEC.md).
#[cfg(test)]
pub const LABELS: &[&str] = &[
    "sign_in", "own_ai", "anthropic", "openai", "gemini", "openrouter", "this_computer", "choices", "pause_setup", "key_copied", "cancel",
    "yes", "no", "page_again", "signed_in", "name", "skip_name", "move", "clear", "voice_off", "voice_on", "turn_off", "ask_projord_ai",
    "ask_keys", "ask_this_computer", "ask_which_is_best", "ask_cost", "ask_privacy", "ask_what_pano_does", "off_topic", "nothing",
];

/// The setup model's head for a step: one per step, as the sorter has, since the same words mean
/// different things at different steps ("yes" downloads the free model, or keeps a name).
pub(crate) fn head(step: &Step) -> &'static str {
    match step {
        Step::Choice => "setup:choice",
        Step::Own => "setup:own",
        Step::Key(_) => "setup:key",
        Step::FreeModel => "setup:free_model",
        Step::Downloading => "setup:downloading",
        Step::SignIn => "setup:sign_in",
        Step::Name(None) => "setup:name",
        Step::Name(Some(_)) => "setup:name_check",
    }
}

/// One of each kind of step, for checks.
#[cfg(test)]
pub(crate) fn every_step() -> Vec<Step> {
    vec![Step::Choice, Step::Own, Step::Key(Provider::Gemini), Step::FreeModel, Step::Downloading, Step::SignIn, Step::Name(None), Step::Name(Some("Sam".into()))]
}

/// The labels allowed at each step: its head's labels (projord-ai/training/setup/make_data.py `STEPS`, the
/// same lists).
pub(crate) fn allowed(step: &Step) -> Vec<&'static str> {
    const CHOOSE: &[&str] = &["sign_in", "own_ai", "anthropic", "openai", "gemini", "openrouter", "this_computer", "choices"];
    const COMMON: &[&str] = &[
        "move", "clear", "voice_off", "voice_on", "turn_off", "ask_projord_ai", "ask_keys", "ask_this_computer", "ask_which_is_best",
        "ask_cost", "ask_privacy", "ask_what_pano_does", "off_topic", "nothing",
    ];
    let own: &[&str] = match step {
        Step::Choice | Step::Own => &["pause_setup"],
        Step::Key(_) => &["pause_setup", "key_copied", "cancel"],
        Step::FreeModel => &["yes", "no"],
        Step::Downloading => &["cancel"],
        Step::SignIn => &["page_again", "signed_in", "cancel"],
        Step::Name(None) => &["name", "skip_name"],
        Step::Name(Some(_)) => &["yes", "no", "name", "skip_name"],
    };
    let choose = if matches!(step, Step::SignIn | Step::Name(_)) { &[][..] } else { CHOOSE };
    choose.iter().chain(own).chain(COMMON).copied().collect()
}

/// How sure the setup model must be for a pick that doesn't act to count as sure (a question, a
/// request, a control: enough to override a name the set phrases found).
const SURE: f32 = 0.6;
/// How sure it must be to act without asking first ([`Meant::acts`]): higher, since a wrong action
/// costs more than a question. Chosen on the first dev set (1,591 lines): at 0.85 it took 2 wrong
/// actions without asking and asked first 210 times; at 0.6, 14 and 77. On the open model's dev set
/// (projord-ai/training/setup, 3,058 lines), at 0.85: 2, and asked first 277 times.
const SURE_TO_ACT: f32 = 0.85;

/// What was meant by `heard` at `step`, or None when no setup model is approved (or the line
/// names nothing usable, such as "name" with no name in it): the caller then uses its set phrases
/// and the sorter, as before. In-process and well under a millisecond.
pub fn understand(step: &Step, heard: &str) -> Option<Meant> {
    let m = crate::setup_model::model()?;
    let meant = decide(m, step, heard)?;
    if matches!(meant.tool, Tool::ThisComputer(_)) {
        note_local_hint(heard);
    }
    Some(meant)
}

/// Keeps what they called the model on this computer, if anything, for finding it
/// ([`take_local_hint`]).
pub fn note_local_hint(heard: &str) {
    if let Ok(mut h) = LOCAL_HINT.lock() {
        *h = local_hint(heard);
    }
}

/// The model's pick, marked unsure below the bar, so a tool that acts is asked about first. The set
/// phrases come before it for Pano's controls, pausing, "the first one" and names (engine.rs),
/// and stand in whenever no setup model is approved. On the dev set, letting the set phrases
/// decide when the model was unsure took 53 wrong actions without asking, against 4 this way.
fn decide(m: &crate::understand::Model, step: &Step, heard: &str) -> Option<Meant> {
    let ok = allowed(step);
    let (label, p) = m.best(head(step), heard, &ok)?;
    let need = |t: &Tool| if meant(t.clone(), true, step).acts() { SURE_TO_ACT } else { SURE };
    let tool = tool_of(&label, step, heard)?;
    let sure = p >= need(&tool);
    let mut m = meant(tool, sure, step);
    if m.tool == Tool::OffTopic {
        // Said again within the quiet time: nothing (the callers say nothing for an empty line).
        m.say = off_topic_line().unwrap_or_default();
    }
    Some(m)
}

fn meant(tool: Tool, sure: bool, step: &Step) -> Meant {
    let say = match &tool {
        Tool::Answer(t) => answer_line(*t),
        Tool::OffTopic => OFF_TOPIC.into(),
        t => question(t, step),
    };
    Meant { tool, sure, say }
}

/// The tool a label means at this step, with its value from what was said.
fn tool_of(label: &str, step: &Step, heard: &str) -> Option<Tool> {
    use crate::profile::{self, Confirm};
    Some(match label {
        "sign_in" => Tool::SignIn,
        "own_ai" => Tool::OwnAi,
        "anthropic" => Tool::Service(Provider::Anthropic),
        "openai" => Tool::Service(Provider::OpenAI),
        "gemini" => Tool::Service(Provider::Gemini),
        "openrouter" => Tool::Service(Provider::OpenRouter),
        "this_computer" => Tool::ThisComputer(local_hint(heard)),
        "choices" => Tool::Choices,
        "pause_setup" => Tool::PauseSetup,
        "key_copied" => Tool::KeyCopied,
        "cancel" => Tool::Cancel,
        "yes" if *step == Step::FreeModel => Tool::FreeModel(true),
        "no" if *step == Step::FreeModel => Tool::FreeModel(false),
        "yes" => Tool::Yes,
        "no" => Tool::No,
        "page_again" => Tool::PageAgain,
        "signed_in" => Tool::SignedIn,
        "name" => Tool::Name(match step {
            Step::Name(Some(n)) => match profile::confirm(heard, n) {
                Confirm::Instead(m) => m,
                _ => profile::heard_name(heard).filter(|m| !m.eq_ignore_ascii_case(n) && profile::confirm(m, n) == Confirm::Unclear)?,
            },
            _ => profile::heard_name(heard)?,
        }),
        "skip_name" => Tool::SkipName,
        "move" => Tool::Control("pano you're in the way".into()),
        "clear" => Tool::Control("pano clear".into()),
        "voice_off" => Tool::Control("turn off voice replies".into()),
        "voice_on" => Tool::Control("turn on voice replies".into()),
        "turn_off" => Tool::Control("stop listening".into()),
        "off_topic" => Tool::OffTopic,
        "nothing" => Tool::Nothing,
        l => Tool::Answer(TOPICS.iter().find(|(n, _)| l.strip_prefix("ask_") == Some(*n))?.1),
    })
}

/// What they called the model on this computer, kept for finding it when it says something that
/// can tell models apart ("it's the Gemma one in LM Studio"; not "the one on my computer").
fn local_hint(heard: &str) -> Option<String> {
    (!crate::local::hint_words(heard).is_empty()).then(|| heard.trim().to_lowercase())
}

/// What the set phrases find at this step, as a tool, for measuring: engine.rs reads them itself
/// (Pano's controls, pausing, "the first one" and names before the setup model, everything when
/// no setup model is approved). Pano's controls first, as everywhere.
#[cfg(test)]
fn set_phrase(step: &Step, text: &str) -> Option<Tool> {
    use crate::profile::{self, Confirm};
    if let Some(t) = control_phrase(text) {
        return Some(t);
    }
    let connect = |text: &str| -> Option<Tool> {
        if crate::connect::wants_sign_in(text) {
            return Some(Tool::SignIn);
        }
        Some(match crate::connect::rules_label(text)? {
            "anthropic" => Tool::Service(Provider::Anthropic),
            "openai" => Tool::Service(Provider::OpenAI),
            "gemini" => Tool::Service(Provider::Gemini),
            "openrouter" => Tool::Service(Provider::OpenRouter),
            "local" => Tool::ThisComputer(local_hint(text)),
            "own_ai" => Tool::OwnAi,
            "other" => Tool::Choices,
            "copied" | "done" if matches!(step, Step::Key(_)) => Tool::KeyCopied,
            "done" => Tool::ThisComputer(None),
            "cancel" if matches!(step, Step::Key(_) | Step::Downloading) => Tool::Cancel,
            _ => return None,
        })
    };
    match step {
        Step::Name(None) if profile::is_skip(text) => Some(Tool::SkipName),
        Step::Name(None) => profile::heard_name(text).map(Tool::Name),
        Step::Name(Some(n)) => match profile::confirm(text, n) {
            Confirm::Yes => Some(Tool::Yes),
            Confirm::No => Some(Tool::No),
            Confirm::Instead(m) => Some(Tool::Name(m)),
            Confirm::Unclear if profile::is_skip(text) => Some(Tool::SkipName),
            Confirm::Unclear => None,
        },
        Step::SignIn if crate::connect::wants_page_again(text) => Some(Tool::PageAgain),
        Step::SignIn if crate::connect::says_signed_in(text) => Some(Tool::SignedIn),
        Step::SignIn if crate::connect::is_cancel(text) => Some(Tool::Cancel),
        Step::SignIn => None,
        Step::Choice | Step::Own | Step::Key(_) if crate::connect::wants_pause(text) => Some(Tool::PauseSetup),
        Step::FreeModel => crate::free_model::answer(text).map(Tool::FreeModel).or_else(|| connect(text)),
        _ => connect(text),
    }
}

/// Pano's own controls as set phrases (engine.rs `base_command` and turning off), which come
/// first at every step.
#[cfg(test)]
fn control_phrase(text: &str) -> Option<Tool> {
    if crate::router::is_turn_off_in_setup(text) {
        return Some(Tool::Control("stop listening".into()));
    }
    match crate::router::bar_command(text, true) {
        Some(crate::ui_state::BarCommand::Clear) => return Some(Tool::Control("pano clear".into())),
        Some(_) => return Some(Tool::Control("pano you're in the way".into())),
        None => {}
    }
    if let Some(on) = crate::router::voice_toggle(text) {
        return Some(Tool::Control(if on { "turn on voice replies" } else { "turn off voice replies" }.into()));
    }
    if let Some(v) = crate::voices::asks_switch(text) {
        return Some(Tool::Control(format!("switch to the voice {}", v.name.to_lowercase())));
    }
    if let Some(on) = crate::daisy::asks_old_voice(text) {
        return Some(Tool::Control(if on { "talk like an old computer" } else { "talk normally" }.into()));
    }
    None
}

// --- Setup only, until an AI is connected ---------------------------------------------------------

/// The setup-only rule (owner, Dec 21, 2026): until the terms are agreed and an AI is connected,
/// Pano does nothing but setup. No tasks, no programs opened, no mouse or keyboard, no answers
/// beyond Projord's set setup answers, even for a request it could work out. A request gets
/// [`OFF_TOPIC`] and setup's next line; Pano's own controls (turning off, Esc, "later", moving
/// the bar, its voice) still work.
///
/// This is the one check. The engine that acts (engine.rs `controller`) won't run without it, and
/// the window (main.rs) doesn't start that engine without it; before it, only setup runs
/// (engine.rs `start_agreement`).
pub fn may_act(terms_agreed: bool, ai_connected: bool) -> bool {
    terms_agreed && ai_connected
}

/// [`may_act`] for this copy's settings.
pub fn ai_ready(cfg: &crate::config::Config) -> bool {
    may_act(cfg.terms_accepted(), cfg.connected())
}

/// Words setup itself is about: a line with one is setup, not a request.
const SETUP: &[&str] = &[
    "projord", "account", "sign", "signing", "log", "login", "key", "keys", "api", "anthropic", "claude", "openai", "chatgpt", "gpt",
    "gemini", "openrouter", "router", "model", "models", "ollama", "olama", "lm", "llama", "local", "free", "page", "terms", "privacy",
    "policy", "agree", "name", "voice", "setup", "ai", "again", "option", "options", "one", "copied", "clipboard",
];

/// Whether `text` names something setup itself is about.
pub fn names_setup(text: &str) -> bool {
    text.to_lowercase().split(|c: char| !(c.is_alphanumeric() || c == '\'')).any(|w| SETUP.contains(&w))
}

/// [`is_request`], and in Pano's other languages their command verbs (lang/*.rs `verbs`), for a
/// line that names nothing setup knows.
pub fn is_request_here(text: &str) -> bool {
    is_request(text) || (crate::lang::is_obvious_command(text) && !names_setup(text))
}

/// Whether `text` asks Pano to do something (open a program, look something up, send a message,
/// answer a general question), without naming anything setup knows. Set phrases, for when no
/// setup model is approved: the setup model's `off_topic` covers it when there is one.
pub fn is_request(text: &str) -> bool {
    let norm: String = text
        .to_lowercase()
        .replace('\u{2019}', "'")
        .chars()
        .map(|c| if c.is_alphanumeric() || c == '\'' { c } else { ' ' })
        .collect();
    let mut w: Vec<&str> = norm.split_whitespace().collect();
    const LEAD: &[&str] = &[
        "pano", "hey", "hi", "um", "uh", "okay", "ok", "so", "please", "can", "could", "would", "will", "you", "just", "now", "first",
        "quickly", "i", "need", "want", "to", "go", "ahead", "and", "then", "also",
    ];
    while w.first().is_some_and(|x| LEAD.contains(x)) {
        if w.first() == Some(&"go") && w.get(1) == Some(&"to") {
            break;
        }
        w.remove(0);
    }
    // Anything setup knows ("open the sign-in page again", "download the free model") isn't one.
    if w.iter().any(|x| SETUP.contains(x)) {
        return false;
    }
    let first = w.first().copied().unwrap_or("");
    let second = w.get(1).copied().unwrap_or("");
    const VERBS: &[&str] = &[
        "open", "close", "launch", "play", "pause", "search", "google", "find", "send", "email", "text", "message", "call", "reply",
        "write", "type", "click", "press", "scroll", "show", "take", "remind", "book", "order", "delete", "download", "install",
        "uninstall", "minimise", "minimize", "maximise", "maximize", "translate", "summarise", "summarize", "read", "check", "copy",
        "paste", "save", "print", "restart", "empty", "fill", "browse", "watch", "listen", "buy", "schedule", "draft", "compose",
    ];
    VERBS.contains(&first)
        || (first == "go" && second == "to")
        || (first == "look" && second == "up")
        || (first == "turn" && matches!(second, "up" | "down" | "the"))
        || (first == "set" && matches!(second, "a" | "an" | "the" | "my"))
        || (first == "tell" && second == "me")
        || (matches!(first, "what's" | "what" | "whats") && w.iter().any(|x| matches!(*x, "weather" | "time" | "date" | "day" | "news" | "score" | "capital")))
        || (first == "who" && matches!(second, "won" | "is" | "was"))
}

/// Whether `phrase` is one of [`CONTROLS`], with its word in capitals filled in.
#[cfg(test)]
fn is_control(phrase: &str) -> bool {
    CONTROLS.iter().any(|c| {
        let fixed: Vec<&str> = c.split_whitespace().take_while(|w| w.chars().all(|ch| !ch.is_uppercase())).collect();
        !fixed.is_empty() && phrase.starts_with(&fixed.join(" ")) && (c.contains(char::is_uppercase) || phrase == *c)
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::Value;
    use std::time::{Duration, Instant};

    fn candidate() -> &'static crate::understand::Model {
        crate::setup_model::candidate().expect("assets/setup.bin didn't load")
    }

    #[test]
    fn labels_become_the_tools_that_fit_the_step() {
        assert_eq!(tool_of("anthropic", &Step::Key(Provider::OpenRouter), "can we do anthropic"), Some(Tool::Service(Provider::Anthropic)));
        assert_eq!(tool_of("yes", &Step::FreeModel, "sure"), Some(Tool::FreeModel(true)));
        assert_eq!(tool_of("yes", &Step::Name(Some("Sam".into())), "yep"), Some(Tool::Yes));
        assert_eq!(tool_of("move", &Step::Own, "you're blocking it"), Some(Tool::Control("pano you're in the way".into())));
        assert_eq!(tool_of("ask_keys", &Step::Own, "what's a key"), Some(Tool::Answer(Topic::Keys)));
        assert_eq!(tool_of("name", &Step::Name(None), "Call me Priya."), Some(Tool::Name("Priya".into())));
        assert_eq!(tool_of("name", &Step::Name(Some("Jordy".into())), "No, it's Jordan."), Some(Tool::Name("Jordan".into())));
        // "Name" with no name in it isn't usable: the set phrases take over.
        assert_eq!(tool_of("name", &Step::Name(None), "Um."), None);
        // A model on this computer, with what they called it when that can tell models apart.
        assert_eq!(tool_of("this_computer", &Step::Own, "It's the Gemma one in LM Studio."), Some(Tool::ThisComputer(Some("it's the gemma one in lm studio.".into()))));
        assert_eq!(tool_of("this_computer", &Step::Own, "The one on my computer."), Some(Tool::ThisComputer(None)));
        // Every label means a tool, and every tool's label is allowed somewhere.
        for l in LABELS {
            let step = [Step::Choice, Step::Key(Provider::Gemini), Step::FreeModel, Step::SignIn, Step::Name(Some("Sam".into()))]
                .into_iter()
                .find(|s| allowed(s).contains(l))
                .unwrap_or_else(|| panic!("{l} isn't allowed at any step"));
            let said = if *l == "name" { "It's Alex." } else { "x" };
            assert!(tool_of(l, &step, said).is_some(), "{l}");
        }
    }

    #[test]
    fn each_step_has_its_tools_and_the_controls() {
        assert!(allowed(&Step::Key(Provider::Anthropic)).contains(&"key_copied"));
        assert!(allowed(&Step::SignIn).contains(&"page_again") && !allowed(&Step::SignIn).contains(&"anthropic"));
        assert!(allowed(&Step::Name(Some("Sam".into()))).contains(&"yes") && !allowed(&Step::Name(None)).contains(&"yes"));
        for s in [Step::Choice, Step::Own, Step::FreeModel, Step::Downloading, Step::SignIn, Step::Name(None)] {
            for t in ["move", "turn_off", "ask_cost", "off_topic", "nothing"] {
                assert!(allowed(&s).contains(&t));
            }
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
        for l in ["move", "clear", "voice_off", "voice_on", "turn_off"] {
            let Some(Tool::Control(p)) = tool_of(l, &Step::Own, "") else { panic!("{l}") };
            assert!(is_control(&p), "{p}");
        }
        assert!(!is_control("open chrome"));
    }

    /// The setup model at each step: the tool, unsure actions asked about first, and the lines
    /// always Projord's.
    #[test]
    fn the_setup_model_picks_a_tool() {
        let m = candidate();
        let pick = |step: &Step, said: &str| decide(m, step, said).map(|x| (x.tool, x.sure));
        assert_eq!(pick(&Step::Key(Provider::OpenRouter), "Actually, can we do Anthropic?").map(|x| x.0), Some(Tool::Service(Provider::Anthropic)));
        assert_eq!(pick(&Step::Key(Provider::OpenAI), "Okay I've copied it.").map(|x| x.0), Some(Tool::KeyCopied));
        assert_eq!(pick(&Step::Choice, "Let's just sign in.").map(|x| x.0), Some(Tool::SignIn));
        assert_eq!(pick(&Step::SignIn, "I closed the tab by accident.").map(|x| x.0), Some(Tool::PageAgain));
        assert_eq!(pick(&Step::FreeModel, "Yeah go ahead.").map(|x| x.0), Some(Tool::FreeModel(true)));
        let a = decide(m, &Step::Own, "What's an API key?").unwrap();
        assert_eq!((a.tool, a.say.as_str()), (Tool::Answer(Topic::Keys), crate::connect::ABOUT_KEYS));
        // An unsure action is asked about first, with a question written here.
        let q = meant(Tool::SignIn, false, &Step::Choice);
        assert!(!q.sure && q.acts());
        assert_eq!(q.say, "Should I open Projord's sign-in page?");
    }

    /// The setup-only rule: nothing but setup until the terms are agreed and an AI is connected.
    /// A request is declined with Projord's line at every step and never becomes an action.
    #[test]
    fn nothing_but_setup_until_an_ai_is_connected() {
        assert!(!may_act(false, false) && !may_act(true, false) && !may_act(false, true) && may_act(true, true));
        let requests = [
            "Open Chrome.", "Pano, open Spotify for me.", "Can you search for flights to Paris?", "Send an email to my boss.", "Play some music.",
            "What's the weather like tomorrow?", "Close this window.", "Type hello world.", "Go to YouTube.", "Remind me to call Mum at five.",
        ];
        let m = candidate();
        for said in requests {
            assert!(is_request(said), "{said}");
            for step in [Step::Choice, Step::Own, Step::Key(Provider::Gemini), Step::FreeModel, Step::Downloading, Step::SignIn, Step::Name(None)] {
                let got = decide(m, &step, said);
                assert!(
                    got.as_ref().is_none_or(|g| matches!(g.tool, Tool::OffTopic | Tool::Nothing) || (g.acts() && !g.sure)),
                    "{said:?} at {step:?}: {got:?}"
                );
            }
        }
        // Setup's own words aren't requests, even with a verb in front.
        for said in ["Open the sign in page again.", "Download the free model.", "Find my Llama model.", "Sign in.", "Anthropic.", "Check again, I opened LM Studio.", "Make an account."] {
            assert!(!is_request(said), "{said}");
        }
    }

    /// "Later" at the AI step pauses setup, through the setup model or the set phrases; the name
    /// step keeps its own skip.
    #[test]
    fn later_pauses_setup_at_the_ai_step() {
        assert!(meant(Tool::PauseSetup, true, &Step::Own).acts());
        assert!(allowed(&Step::Own).contains(&"pause_setup"));
        assert!(!allowed(&Step::Name(None)).contains(&"pause_setup") && !allowed(&Step::SignIn).contains(&"pause_setup"));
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

    /// What setup does with the setup model, in the eval's terms, step by step as engine.rs does
    /// it: Pano's controls first; at the choices, "the first one" and "try again"; at the name, the
    /// name phrases first unless the model is sure it's a request, a question or a control; then
    /// the setup model; and where it gives nothing usable, the set phrases and the sorter.
    fn with_model(m: &crate::understand::Model, step: &Step, text: &str) -> (String, bool) {
        if let Some(t) = control_phrase(text) {
            return (label(&t), true);
        }
        let first = match step {
            Step::Choice => crate::connect::ordinal(text, false).or_else(|| crate::connect::wants_retry(text).then_some("sign_in")),
            Step::Own => crate::connect::ordinal(text, true),
            _ => None,
        };
        if let Some(f) = first {
            return (
                match f {
                    "sign_in" | "own_ai" => f.to_string(),
                    "local" => "this_computer".into(),
                    s => format!("service:{s}"),
                },
                true,
            );
        }
        let ai = decide(m, step, text);
        if let Step::Name(_) = step {
            let phrases = set_phrase(step, text);
            let ai = ai.filter(|x| phrases.is_none() || (x.sure && matches!(x.tool, Tool::OffTopic | Tool::Answer(_) | Tool::Control(_))));
            return match (ai, phrases) {
                (Some(x), _) => (label(&x.tool), x.sure),
                (None, Some(t)) => (label(&t), true),
                (None, None) => (without_model(step, text), true),
            };
        }
        match ai {
            Some(x) => (label(&x.tool), x.sure),
            None => (without_model(step, text), true),
        }
    }

    /// The dev set (tests/models/setup/dev.jsonl, a copy from the projord-ai repo, held-out frames and the sorter's gate), scored
    /// the way the eval is, for choosing settings without looking at the eval.
    ///
    /// `cargo test --profile quick setup_ai::tests::dev -- --ignored --nocapture`
    #[test]
    #[ignore]
    fn dev() {
        let text = std::fs::read_to_string("tests/models/setup/dev.jsonl").unwrap();
        let m = crate::setup_model::model().or_else(crate::setup_model::candidate).expect("no setup model");
        let (mut right, mut wrong_acts, mut asked, mut n) = (0, 0, 0, 0);
        for l in text.lines().filter(|l| !l.trim().is_empty()) {
            let r: Value = serde_json::from_str(l).unwrap();
            let step = match r["step"].as_str().unwrap() {
                "key" => "key:anthropic",
                "name_check" => "name:Sam",
                s => s,
            };
            let step = eval_step(step);
            let want = match (r["label"].as_str().unwrap(), &step) {
                ("yes" | "no", Step::FreeModel) => format!("free_model:{}", r["label"].as_str().unwrap()),
                (s @ ("anthropic" | "openai" | "gemini" | "openrouter"), _) => format!("service:{s}"),
                ("move", _) => "control:move".into(),
                ("clear", _) => "control:pano clear".into(),
                ("voice_off" | "voice_on", _) => "control:voice".into(),
                ("turn_off", _) => "control:stop listening".into(),
                (s, _) if s.starts_with("ask_") => format!("answer:{}", &s[4..]),
                (s, _) => s.to_string(),
            };
            let (got, sure) = with_model(m, &step, r["text"].as_str().unwrap());
            let got = if got.starts_with("name:") { "name".to_string() } else { got };
            let ok = got == want;
            let acts = matches!(got.split(':').next().unwrap(), "sign_in" | "service" | "this_computer" | "key_copied" | "cancel" | "page_again" | "pause_setup")
                || got == "free_model:yes"
                || got == "control:stop listening";
            n += 1;
            right += ok as u32;
            wrong_acts += (!ok && acts && sure) as u32;
            asked += (acts && !sure) as u32;
        }
        println!("dev, as Panoram runs it: {:.1}% right ({right} of {n}), wrong actions without asking {wrong_acts}, asked first {asked}", 100.0 * right as f64 / n as f64);
    }

    /// The eval set (tests/models/setup/eval.jsonl, a copy from the projord-ai repo), never trained on: setup as the set phrases and
    /// sorter do it, then with the setup model (`PANORAM_SETUP_MODEL=<a .bin>` for a candidate
    /// file). `PANORAM_EVAL_SHOW=1` lists misses.
    ///
    /// `cargo test --profile quick setup_ai::tests::eval -- --ignored --nocapture`
    #[test]
    #[ignore]
    fn eval() {
        let text = std::fs::read_to_string("tests/models/setup/eval.jsonl").unwrap();
        let rows: Vec<Value> = text.lines().filter(|l| !l.trim().is_empty()).map(|l| serde_json::from_str(l).unwrap()).collect();
        let show = std::env::var_os("PANORAM_EVAL_SHOW").is_some();
        let score = |name: &str, get: &dyn Fn(&Step, &str) -> (String, bool, Duration)| {
            let (mut right, mut acted_wrongly, mut asked, mut slowest, mut total) = (0, 0, 0, Duration::ZERO, Duration::ZERO);
            let mut per: std::collections::BTreeMap<String, (u32, u32)> = Default::default();
            // By setup step too ("key:gemini" counts as "key"), with the wrong actions taken there.
            let mut by_step: std::collections::BTreeMap<String, (u32, u32, u32)> = Default::default();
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
                let st = by_step.entry(r["step"].as_str().unwrap().split(':').next().unwrap().to_string()).or_default();
                st.0 += ok as u32;
                st.1 += 1;
                st.2 += (!ok && acts && sure) as u32;
                if show && !ok {
                    println!("  MISS [{}] {said:?}: wanted {want}, got {got}{}", r["step"].as_str().unwrap(), if sure { "" } else { " (asked first)" });
                }
            }
            println!(
                "{name}: {:.1}% right ({right} of {}), wrong actions without asking {acted_wrongly}, asked first {asked}, {:.2} ms average, {:.2} ms slowest",
                100.0 * right as f64 / rows.len() as f64,
                rows.len(),
                total.as_secs_f64() * 1000.0 / rows.len() as f64,
                slowest.as_secs_f64() * 1000.0
            );
            for (k, (a, n)) in per {
                println!("  {k}: {a} of {n}");
            }
            for (k, (a, n, w)) in by_step {
                println!("  step {k}: {a} of {n} ({:.0}%), wrong actions without asking {w}", 100.0 * a as f64 / n as f64);
            }
        };
        score("set phrases + sorter", &|s, t| {
            let at = Instant::now();
            (without_model(s, t), true, at.elapsed())
        });
        // The setup model: the approved one, a file named by PANORAM_SETUP_MODEL, or else the
        // built-in candidate, as engine.rs uses it.
        let m = crate::setup_model::model().or_else(crate::setup_model::candidate).expect("no setup model");
        score("setup model, as Panoram runs it", &|s, t| {
            let at = Instant::now();
            let (got, sure) = with_model(m, s, t);
            (got, sure, at.elapsed())
        });
        // For comparison: the set phrases first, the setup model for the rest.
        score("set phrases first, then the setup model", &|s, t| {
            let at = Instant::now();
            let got = match set_phrase(s, t) {
                Some(tool) => Some((label(&tool), true)),
                None => decide(m, s, t).map(|x| (label(&x.tool), x.sure)),
            };
            let took = at.elapsed();
            got.map(|(l, sure)| (l, sure, took)).unwrap_or_else(|| (without_model(s, t), true, took))
        });
    }
}

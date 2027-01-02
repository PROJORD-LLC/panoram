//! Setup understood by Pano's setup model (owner, Dec 21, 2026): a small part of Projord AI that
//! runs on this computer (setup_model.rs), so it works offline and before the terms, and nothing
//! said during setup leaves the computer. Setup's steps are its tools; it picks one, and the setup
//! steps in engine.rs carry it out as they would a set phrase. It's the same Pano, only more
//! hesitant: when it isn't sure, Pano asks before acting.
//!
//! Setup is one path (owner, Dec 25, 2026): agreeing to the terms by voice, which makes the free
//! Projord account (account.rs), then the name and the Training Program question. The setup model
//! takes the name step. It doesn't talk freely: questions about Panoram get answers Projord wrote
//! ([`answer_line`]); anything else is declined briefly and setup goes on ([`OFF_TOPIC`]). Every
//! line Pano says is written here or in connect.rs, never by the model.
//!
//! The setup model is the sorter's kind of model, for all of setup (setup_model.rs): in-process,
//! offline, well under a millisecond. Until a version is approved, [`understand`] gives None and setup uses
//! its set phrases and the sorter (understand.rs), as before.
//!
//! Until the account is ready, Pano does nothing but setup ([`may_act`]).

use std::sync::Mutex;

/// Where setup is, for the tools that fit it.
#[derive(Clone, Debug, PartialEq)]
pub enum Step {
    /// What to call them, or checking the name given (`Some`).
    Name(Option<String>),
}

/// A question about Panoram, answered with a line Projord wrote. The setup model names them all.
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
    Name(String),
    Yes,
    No,
    SkipName,
    /// One of Pano's own controls, as its phrase (engine.rs `base_command`).
    Control(String),
    /// A question about setup or Panoram.
    Answer(Topic),
    /// Asked for something Pano can do only once setup is done.
    OffTopic,
    /// Not said to Pano.
    Nothing,
    /// The router model read a yes, a skip or a name it wasn't sure enough of, or a name that isn't
    /// words heard: Pano asks again.
    Unclear,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Meant {
    pub tool: Tool,
    /// False when Pano isn't sure: a tool that does something is asked about first.
    pub sure: bool,
    /// The question to ask before acting, or the answer to a question ([`Tool::Answer`],
    /// [`Tool::OffTopic`]). Always a line written here, never the model's own words.
    pub say: String,
    /// True when the router model read it: it's taken before the set phrases.
    pub decides: bool,
}

impl Meant {
    /// Whether the tool does something that's asked about first when Pano isn't sure: turning off.
    /// Whether taking it does something that isn't asked about again: turning off, saving the name
    /// on a yes, skipping the name. These need SURE_TO_ACT. "Look at that" was taken as a yes to the
    /// name and saved it (Dec 25, 2026).
    pub fn acts(&self) -> bool {
        matches!(&self.tool, Tool::Control(p) if crate::router::is_turn_off_in_setup(p))
            || matches!(self.tool, Tool::Yes | Tool::SkipName)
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

/// The answer to a question about Panoram during setup.
pub fn answer_line(t: Topic) -> String {
    match t {
        Topic::ProjordAi | Topic::WhichIsBest => "Panoram uses Projord's AI, through the free Projord account made when you agreed to the terms, unless you choose your own. With Projord's AI, I pick a good model for each request. The Free plan has some use every day, and paid plans have more.".into(),
        Topic::Keys => "You can use your own key from Anthropic, OpenAI, Google or OpenRouter, or a model on this computer. Right after the terms, I'll ask whether you'd like Projord's AI or your own, and you can change it any time.".into(),
        Topic::ThisComputer => "Setup and my own controls work on this computer. Anything else you ask goes to the AI you choose: Projord's AI, the service whose key you add, or a model on this computer.".into(),
        Topic::Cost => "Projord's AI has a Free plan with some use every day, and paid plans for more. With your own key, the service bills you for what you use, and a model on this computer costs nothing.".into(),
        Topic::Privacy => "What you say becomes text on this computer. Once setup is done, that text and pictures of your screen go to the AI you choose when you ask me for something: Projord's AI, the service whose key you add, or a model on this computer. Until then, what you say stays here.".into(),
        Topic::WhatPanoDoes => "Once setup is done, I can use this computer for you when you ask: open programs and pages, click, type, and answer questions.".into(),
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
fn question(tool: &Tool) -> String {
    match tool {
        Tool::Control(_) => "Should I turn off?".into(),
        _ => String::new(),
    }
}

// --- What was meant ------------------------------------------------------------------------------

/// The labels of the setup model's step heads: setup's tools as the model names them
/// (projord-ai/training/setup/SPEC.md).
#[cfg(test)]
pub const LABELS: &[&str] = &[
    "yes", "no", "name", "skip_name", "move", "clear", "voice_off", "voice_on", "turn_off", "ask_projord_ai", "ask_keys",
    "ask_this_computer", "ask_which_is_best", "ask_cost", "ask_privacy", "ask_what_pano_does", "off_topic", "nothing",
];

/// The setup model's head for a step: one per step, as the sorter has, since the same words mean
/// different things at different steps ("yes" keeps a name being checked).
pub(crate) fn head(step: &Step) -> &'static str {
    match step {
        Step::Name(None) => "setup:name",
        Step::Name(Some(_)) => "setup:name_check",
    }
}

/// One of each kind of step, for checks (setup_model::fits checks an updated model with it).
pub(crate) fn every_step() -> Vec<Step> {
    vec![Step::Name(None), Step::Name(Some("Sam".into()))]
}

/// The labels allowed at each step: its head's labels (projord-ai/training/setup/make_data.py `STEPS`, the
/// same lists).
pub(crate) fn allowed(step: &Step) -> Vec<&'static str> {
    const COMMON: &[&str] = &[
        "move", "clear", "voice_off", "voice_on", "turn_off", "ask_projord_ai", "ask_keys", "ask_this_computer", "ask_which_is_best",
        "ask_cost", "ask_privacy", "ask_what_pano_does", "off_topic", "nothing",
    ];
    let own: &[&str] = match step {
        Step::Name(None) => &["name", "skip_name"],
        Step::Name(Some(_)) => &["yes", "no", "name", "skip_name"],
    };
    own.iter().chain(COMMON).copied().collect()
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
/// and the sorter, as before. In-process and well under a millisecond. The router model reads it
/// first once a version is released (router_model::RELEASE; plan X), with setup's guards below.
pub fn understand(step: &Step, heard: &str) -> Option<Meant> {
    if let Some(m) = crate::router_model::for_setup().and_then(|r| decide_router(r, step, heard)) {
        return Some(m);
    }
    decide(crate::setup_model::model()?, step, heard)
}

/// How sure the router model must be for a yes that saves the name, or for skipping it; below
/// that Pano asks again.
const SURE_TO_SAVE: f32 = 0.85;

/// Words that are never part of a name in what was heard: how a name is given or corrected
/// ("call me", "it's pronounced"), not the name.
const NEVER_IN_NAMES: &[&str] = &[
    "call", "called", "me", "name", "named", "names", "is", "it's", "its", "pronounced", "pronounce", "said", "say", "says",
    "spelled", "spell", "spelt", "i", "i'm", "im", "my", "no", "yes", "not", "just", "actually", "please",
];

/// The name the router model read, kept only when it's words of what was heard, passes
/// profile.rs's check, and holds none of [`NEVER_IN_NAMES`].
fn name_heard(name: &str, heard: &str) -> Option<String> {
    let words = |s: &str| -> Vec<String> {
        s.to_lowercase().replace('\u{2019}', "'").split(|c: char| !(c.is_alphanumeric() || c == '\'' || c == '-')).filter(|w| !w.is_empty()).map(String::from).collect()
    };
    let (n, h) = (words(name), words(heard));
    if n.is_empty() || !h.windows(n.len()).any(|w| w == n.as_slice()) || n.iter().any(|w| NEVER_IN_NAMES.contains(&w.as_str())) {
        return None;
    }
    crate::profile::clean(name)
}

/// The router model's read as one of setup's tools, with setup's guards: a name must be words
/// heard, and a yes or a skip needs [`SURE_TO_SAVE`].
fn router_tool(read: &crate::router_model::SetupRead, step: &Step, heard: &str) -> Tool {
    let checking = match step {
        Step::Name(c) => c.as_deref(),
    };
    match read.label.as_str() {
        "yes" | "skip_name" if read.p < SURE_TO_SAVE => Tool::Unclear,
        "name" => match read.name.as_deref().and_then(|n| name_heard(n, heard)) {
            Some(n) if checking.is_some_and(|c| c.eq_ignore_ascii_case(&n)) => {
                if read.p >= SURE_TO_SAVE {
                    Tool::Yes
                } else {
                    Tool::Unclear
                }
            }
            Some(n) => Tool::Name(n),
            None => Tool::Unclear,
        },
        l => tool_of(l, step, heard).unwrap_or(Tool::Unclear),
    }
}

/// What the router model read at `step`, or None when it couldn't run (logged).
fn decide_router(r: &crate::router_model::Runner, step: &Step, heard: &str) -> Option<Meant> {
    let checking = match step {
        Step::Name(c) => c.as_deref(),
    };
    let read = match r.setup(checking, heard, &allowed(step)) {
        Ok(x) => x,
        Err(e) => {
            crate::logs::append("router model", &format!("setup read failed: {e:#}"));
            return None;
        }
    };
    let tool = router_tool(&read, step, heard);
    let need = if meant(tool.clone(), true).acts() { SURE_TO_ACT } else { SURE };
    // Anything else it isn't sure of is asked about again rather than acted on.
    let tool = if read.p < need && !matches!(tool, Tool::Nothing | Tool::Unclear) { Tool::Unclear } else { tool };
    let mut m = meant(tool, true);
    m.decides = true;
    if m.tool == Tool::OffTopic {
        m.say = off_topic_line().unwrap_or_default();
    }
    Some(m)
}


/// The model's pick, marked unsure below the bar, so a tool that acts is asked about first. The set
/// phrases come before it for Pano's controls and names (engine.rs),
/// and stand in whenever no setup model is approved. On the dev set, letting the set phrases
/// decide when the model was unsure took 53 wrong actions without asking, against 4 this way.
fn decide(m: &crate::understand::Model, step: &Step, heard: &str) -> Option<Meant> {
    let ok = allowed(step);
    let (label, p) = m.best(head(step), heard, &ok)?;
    let need = |t: &Tool| if meant(t.clone(), true).acts() { SURE_TO_ACT } else { SURE };
    let tool = tool_of(&label, step, heard)?;
    let sure = p >= need(&tool);
    let mut m = meant(tool, sure);
    if m.tool == Tool::OffTopic {
        // Said again within the quiet time: nothing (the callers say nothing for an empty line).
        m.say = off_topic_line().unwrap_or_default();
    }
    Some(m)
}

fn meant(tool: Tool, sure: bool) -> Meant {
    let say = match &tool {
        Tool::Answer(t) => answer_line(*t),
        Tool::OffTopic => OFF_TOPIC.into(),
        t => question(t),
    };
    Meant { tool, sure, say, decides: false }
}

/// The tool a label means at this step, with its value from what was said.
fn tool_of(label: &str, step: &Step, heard: &str) -> Option<Tool> {
    use crate::profile::{self, Confirm};
    Some(match label {
        "yes" => Tool::Yes,
        "no" => Tool::No,
        "name" => Tool::Name(match step {
            Step::Name(Some(n)) => match profile::confirm(heard, n) {
                Confirm::Instead(m) => m,
                _ => profile::heard_name(heard).filter(|m| !m.eq_ignore_ascii_case(n) && profile::confirm(m, n) == Confirm::Unclear)?,
            },
            Step::Name(None) => profile::heard_name(heard)?,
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

/// What the set phrases find at this step, as a tool, for measuring: engine.rs reads them itself
/// (Pano's controls, pausing, "the first one" and names before the setup model, everything when
/// no setup model is approved). Pano's controls first, as everywhere.
#[cfg(test)]
fn set_phrase(step: &Step, text: &str) -> Option<Tool> {
    use crate::profile::{self, Confirm};
    if let Some(t) = control_phrase(text) {
        return Some(t);
    }
    match step {
        Step::Name(None) if profile::is_skip(text) => Some(Tool::SkipName),
        Step::Name(None) => profile::heard_name(text).map(Tool::Name),
        Step::Name(Some(n)) => match profile::confirm(text, n) {
            Confirm::Yes => Some(Tool::Yes),
            Confirm::No => Some(Tool::No),
            Confirm::Instead(m) => Some(Tool::Name(m)),
            // The same name said their way (engine.rs learns its sound): the name stands.
            Confirm::Sound => Some(Tool::Name(n.clone())),
            Confirm::Unclear if profile::is_skip(text) => Some(Tool::SkipName),
            Confirm::Unclear => None,
        },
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

// --- Setup only, until the account is ready --------------------------------------------------------

/// The setup-only rule (owner, Dec 21, 2026): until the terms are agreed and the Projord account is
/// ready (signed in),
/// Pano does nothing but setup. No tasks, no programs opened, no mouse or keyboard, no answers
/// beyond Projord's set setup answers, even for a request it could work out. A request gets
/// [`OFF_TOPIC`] and setup's next line; Pano's own controls (turning off, Esc, "later", moving
/// the bar, its voice) still work.
///
/// This is the one check. The engine that acts (engine.rs `controller`) won't run without it, and
/// the window (main.rs) doesn't start that engine without it; before it, only setup runs
/// (engine.rs `start_agreement`).
pub fn may_act(terms_agreed: bool, account_ready: bool) -> bool {
    terms_agreed && account_ready
}

/// [`may_act`] for this copy's settings.
pub fn ai_ready(cfg: &crate::config::Config) -> bool {
    may_act(cfg.terms_accepted(), cfg.set_up())
}

/// Words setup itself is about: a line with one is setup, not a request.
const SETUP: &[&str] = &[
    "projord", "account", "sign", "signing", "log", "login", "key", "keys", "api", "model", "models", "free", "page", "terms", "privacy",
    "policy", "agree", "name", "voice", "setup", "ai", "again", "option", "options", "one",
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
    // Anything setup knows ("open the sign-in page again") isn't one.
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

    /// The built-in setup model; None (the test stops) when this build doesn't carry it.
    fn candidate() -> Option<&'static crate::understand::Model> {
        if crate::setup_model::not_built_in() {
            return None;
        }
        Some(crate::setup_model::candidate().expect("assets/setup.bin didn't load"))
    }

    #[test]
    fn labels_become_the_tools_that_fit_the_step() {
        assert_eq!(tool_of("yes", &Step::Name(Some("Sam".into())), "yep"), Some(Tool::Yes));
        assert_eq!(tool_of("move", &Step::Name(None), "you're blocking it"), Some(Tool::Control("pano you're in the way".into())));
        assert_eq!(tool_of("ask_keys", &Step::Name(None), "what's a key"), Some(Tool::Answer(Topic::Keys)));
        assert_eq!(tool_of("name", &Step::Name(None), "Call me Priya."), Some(Tool::Name("Priya".into())));
        assert_eq!(tool_of("name", &Step::Name(Some("Jordy".into())), "No, it's Jordan."), Some(Tool::Name("Jordan".into())));
        // "Name" with no name in it isn't usable: the set phrases take over.
        assert_eq!(tool_of("name", &Step::Name(None), "Um."), None);
        // Every label means a tool, and every label is allowed somewhere.
        for l in LABELS {
            let step = every_step().into_iter().rev().find(|s| allowed(s).contains(l)).unwrap_or_else(|| panic!("{l} isn't allowed at any step"));
            let said = if *l == "name" { "It's Alex." } else { "x" };
            assert!(tool_of(l, &step, said).is_some(), "{l}");
        }
    }

    #[test]
    fn each_step_has_its_tools_and_the_controls() {
        assert!(allowed(&Step::Name(Some("Sam".into()))).contains(&"yes") && !allowed(&Step::Name(None)).contains(&"yes"));
        for s in every_step() {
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
            let Some(Tool::Control(p)) = tool_of(l, &Step::Name(None), "") else { panic!("{l}") };
            assert!(is_control(&p), "{p}");
        }
        assert!(!is_control("open chrome"));
    }

    /// The setup model at the name step: the tool, and the lines always Projord's.
    #[test]
    fn the_setup_model_picks_a_tool() {
        let Some(m) = candidate() else { return };
        let a = decide(m, &Step::Name(None), "What's an API key?").unwrap();
        assert_eq!((a.tool, a.say.as_str()), (Tool::Answer(Topic::Keys), answer_line(Topic::Keys).as_str()));
        // An unsure action is asked about first, with a question written here.
        let q = meant(Tool::Control("stop listening".into()), false);
        assert!(!q.sure && q.acts());
        assert_eq!(q.say, "Should I turn off?");
    }

    /// The setup-only rule: nothing but setup until the terms are agreed and the account is ready.
    /// A request is declined with Projord's line and never becomes an action.
    #[test]
    fn nothing_but_setup_until_the_account_is_ready() {
        assert!(!may_act(false, false) && !may_act(true, false) && !may_act(false, true) && may_act(true, true));
        let requests = [
            "Open Chrome.", "Pano, open Spotify for me.", "Can you search for flights to Paris?", "Send an email to my boss.", "Play some music.",
            "What's the weather like tomorrow?", "Close this window.", "Type hello world.", "Go to YouTube.", "Remind me to call Mum at five.",
        ];
        let Some(m) = candidate() else { return };
        for said in requests {
            assert!(is_request(said), "{said}");
            for step in every_step() {
                let got = decide(m, &step, said);
                assert!(
                    got.as_ref().is_none_or(|g| matches!(g.tool, Tool::OffTopic | Tool::Nothing | Tool::Name(_)) || (g.acts() && !g.sure)),
                    "{said:?} at {step:?}: {got:?}"
                );
            }
        }
        // Setup's own words aren't requests, even with a verb in front.
        for said in ["Open the sign in page again.", "Sign in.", "Make an account."] {
            assert!(!is_request(said), "{said}");
        }
    }

    /// Every answer is plain and tells the person nothing to say; one about the AI names both
    /// choices, Projord's AI and the person's own.
    #[test]
    fn answers_are_plain() {
        for (_, t) in TOPICS {
            let a = answer_line(*t);
            assert!(!a.contains('"') && !a.contains('\u{201c}'), "{a}");
            if a.contains("your own") || a.contains("your key") || a.contains("key you add") {
                assert!(a.contains("Projord's AI"), "{a}");
            }
        }
    }

    // --- Evaluation -----------------------------------------------------------------------------

    /// The name steps of the eval files; the other steps are gone from setup.
    fn eval_step(s: &str) -> Option<Step> {
        match s {
            "name" => Some(Step::Name(None)),
            "name_check" => Some(Step::Name(Some("Sam".into()))),
            s if s.starts_with("name:") => Some(Step::Name(Some(s[5..].to_string()))),
            _ => None,
        }
    }

    /// A tool as the eval file writes it ("control:move").
    fn label(t: &Tool) -> String {
        match t {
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
            Tool::Unclear => "ask_again".into(),
        }
    }

    /// What setup does without the setup model (set phrases), in the eval's terms.
    fn without_model(step: &Step, text: &str) -> String {
        use crate::profile::Confirm;
        if let Some(t) = control_phrase(text) {
            return label(&t);
        }
        match step {
            Step::Name(None) if crate::profile::is_skip(text) => "skip_name".into(),
            Step::Name(None) => crate::profile::heard_name(text).map(|n| format!("name:{}", n.to_lowercase())).unwrap_or("nothing".into()),
            Step::Name(Some(n)) => match crate::profile::understood(text, n) {
                None => "skip_name".into(),
                Some(Confirm::Yes) => "yes".into(),
                Some(Confirm::No) => "no".into(),
                Some(Confirm::Instead(m)) => format!("name:{}", m.to_lowercase()),
                Some(Confirm::Sound) => format!("name:{}", n.to_lowercase()),
                Some(Confirm::Unclear) => "nothing".into(),
            },
        }
    }

    /// What setup does with the setup model, in the eval's terms, as engine.rs does it: Pano's
    /// controls first; the name phrases first unless the model is sure it's a request, a question
    /// or a control; then the setup model; and where it gives nothing usable, the set phrases.
    fn with_model(m: &crate::understand::Model, step: &Step, text: &str) -> (String, bool) {
        if let Some(t) = control_phrase(text) {
            return (label(&t), true);
        }
        let ai = decide(m, step, text);
        let phrases = set_phrase(step, text);
        let ai = ai.filter(|x| phrases.is_none() || (x.sure && matches!(x.tool, Tool::OffTopic | Tool::Answer(_) | Tool::Control(_))));
        match (ai, phrases) {
            (Some(x), _) => (label(&x.tool), x.sure),
            (None, Some(t)) => (label(&t), true),
            (None, None) => (without_model(step, text), true),
        }
    }

    /// The dev set's name lines (tests/models/setup/dev.jsonl, a copy from the projord-ai repo),
    /// scored the way the eval is.
    ///
    /// `cargo test --profile quick setup_ai::tests::dev -- --ignored --nocapture`
    #[test]
    #[ignore]
    fn dev() {
        let text = std::fs::read_to_string("tests/models/setup/dev.jsonl").unwrap();
        let m = crate::setup_model::model().or_else(crate::setup_model::candidate).expect("no setup model");
        let (mut right, mut n) = (0, 0);
        for l in text.lines().filter(|l| !l.trim().is_empty()) {
            let r: Value = serde_json::from_str(l).unwrap();
            let Some(step) = eval_step(r["step"].as_str().unwrap()) else { continue };
            let want = match r["label"].as_str().unwrap() {
                "move" => "control:move".to_string(),
                "clear" => "control:pano clear".into(),
                "voice_off" | "voice_on" => "control:voice".into(),
                "turn_off" => "control:stop listening".into(),
                s if s.starts_with("ask_") => format!("answer:{}", &s[4..]),
                s => s.to_string(),
            };
            let (got, _) = with_model(m, &step, r["text"].as_str().unwrap());
            let got = if got.starts_with("name:") { "name".to_string() } else { got };
            n += 1;
            right += (got == want) as u32;
        }
        println!("dev name lines, as Panoram runs it: {:.1}% right ({right} of {n})", 100.0 * right as f64 / n.max(1) as f64);
    }

    /// The eval set's name lines, never trained on, so kept out of this public repo: projord-ai's
    /// training/setup/eval.jsonl beside this checkout, or the file `PANORAM_SETUP_EVAL` names. The set
    /// phrases, then the setup model. `PANORAM_EVAL_SHOW=1` lists misses.
    ///
    /// `cargo test --profile quick setup_ai::tests::eval -- --ignored --nocapture`
    #[test]
    #[ignore]
    fn eval() {
        let path = std::env::var("PANORAM_SETUP_EVAL").unwrap_or_else(|_| "../projord-ai/training/setup/eval.jsonl".into());
        let Ok(text) = std::fs::read_to_string(&path) else {
            println!("no eval set at {path}: it lives in projord-ai, kept out of this public repo");
            return;
        };
        let rows: Vec<(Step, Value)> = text
            .lines()
            .filter(|l| !l.trim().is_empty())
            .filter_map(|l| {
                let r: Value = serde_json::from_str(l).unwrap();
                Some((eval_step(r["step"].as_str().unwrap())?, r))
            })
            .collect();
        let show = std::env::var_os("PANORAM_EVAL_SHOW").is_some();
        let score = |name: &str, get: &dyn Fn(&Step, &str) -> String| {
            let (mut right, mut total) = (0, Duration::ZERO);
            for (step, r) in &rows {
                let (said, want) = (r["text"].as_str().unwrap(), r["want"].as_str().unwrap());
                let at = Instant::now();
                let got = get(step, said);
                total += at.elapsed();
                right += (got == want) as u32;
                if show && got != want {
                    println!("  MISS {said:?}: wanted {want}, got {got}");
                }
            }
            println!("{name}: {right} of {} right, {:.2} ms average", rows.len(), total.as_secs_f64() * 1000.0 / rows.len().max(1) as f64);
        };
        score("set phrases", &without_model);
        let m = crate::setup_model::model().or_else(crate::setup_model::candidate).expect("no setup model");
        score("setup model, as Panoram runs it", &|s, t| with_model(m, s, t).0);
    }

    // --- The router model against setup as it runs today ----------------------------------------

    /// Both paths in engine.rs's order: Pano's controls, then skipping by phrase, then the model.
    fn grade_one(router: Option<&crate::router_model::Runner>, step: &Step, text: &str) -> String {
        if let Some(t) = control_phrase(text) {
            return label(&t);
        }
        if crate::profile::is_skip(text) {
            return "skip_name".into();
        }
        match router {
            None => with_model(candidate().expect("this build carries no setup model"), step, text).0,
            Some(r) => match decide_router(r, step, text) {
                Some(m) => label(&m.tool),
                None => with_model(candidate().expect("this build carries no setup model"), step, text).0,
            },
        }
    }

    /// The router model named by `PANORAM_ROUTER_MODEL` against setup as it runs today (set phrases
    /// and setup-1), on `PANORAM_GRADE_ROWS` (jsonl: set, step, checking, text, want, accept).
    ///
    /// `cargo test --profile quick setup_ai::tests::grade_router_model -- --ignored --nocapture`
    #[test]
    #[ignore]
    fn grade_router_model() {
        let rows: Vec<Value> = std::fs::read_to_string(std::env::var("PANORAM_GRADE_ROWS").expect("PANORAM_GRADE_ROWS"))
            .unwrap()
            .lines()
            .filter(|l| !l.trim().is_empty())
            .map(|l| serde_json::from_str(l).unwrap())
            .collect();
        let path = std::env::var("PANORAM_ROUTER_MODEL").expect("PANORAM_ROUTER_MODEL");
        let router = crate::router_model::Runner::load(std::path::Path::new(&path)).unwrap();
        let show = std::env::var_os("PANORAM_EVAL_SHOW").is_some();
        let mut sets: Vec<String> = vec![];
        for r in &rows {
            let s = r["set"].as_str().unwrap_or("dev").to_string();
            if !sets.contains(&s) {
                sets.push(s);
            }
        }
        let mut json = serde_json::Map::new();
        for (who, model) in [("old", None), ("new", Some(&router))] {
            let mut per = serde_json::Map::new();
            for set in &sets {
                let (mut n, mut right, mut wrong_saves, mut wrong_yes, mut again, mut total) = (0, 0, 0, 0, 0, Duration::ZERO);
                for r in rows.iter().filter(|r| r["set"].as_str().unwrap_or("dev") == set) {
                    let step = match r["step"].as_str().unwrap() {
                        "name" => Step::Name(None),
                        _ => Step::Name(Some(r["checking"].as_str().unwrap_or("Sam").to_string())),
                    };
                    let text = r["text"].as_str().unwrap();
                    let want = r["want"].as_str().unwrap().to_lowercase();
                    let accept: Vec<String> = r["accept"].as_array().map(|a| a.iter().filter_map(|x| x.as_str()).map(str::to_lowercase).collect()).unwrap_or_default();
                    let at = Instant::now();
                    let got = grade_one(model, &step, text);
                    total += at.elapsed();
                    let ok = got == want || accept.contains(&got);
                    n += 1;
                    right += ok as u32;
                    again += (got == "ask_again") as u32;
                    if !ok && (got == "yes" || got.starts_with("name:")) {
                        wrong_saves += 1;
                    }
                    if !ok && got == "yes" {
                        wrong_yes += 1;
                    }
                    if show && !ok {
                        println!("  MISS {who} {set} {step:?} {text:?}: wanted {want}, got {got}");
                    }
                }
                let ms = total.as_secs_f64() * 1000.0 / n.max(1) as f64;
                println!("grade {who} {set}: {right} of {n} right, {wrong_saves} wrong saves, {wrong_yes} wrong yes, {again} asked again, {ms:.1} ms average");
                per.insert(set.clone(), serde_json::json!({"n": n, "right": right, "wrong_saves": wrong_saves, "wrong_yes": wrong_yes, "ask_again": again, "ms": ms}));
            }
            json.insert(who.into(), Value::Object(per));
        }
        json.insert("model".into(), Value::String(router.model.version.clone()));
        println!("grade json: {}", Value::Object(json));
    }

    /// The guards on the router model's reads, without a model.
    #[test]
    fn router_reads_are_guarded() {
        use crate::router_model::SetupRead;
        let read = |label: &str, p: f32, name: Option<&str>| SetupRead { label: label.into(), p, name: name.map(String::from) };
        let check = Step::Name(Some("Jordan".into()));
        // An unsure yes never saves, nor an unsure skip.
        assert_eq!(router_tool(&read("yes", 0.6, None), &check, "Look at that"), Tool::Unclear);
        assert_eq!(router_tool(&read("skip_name", 0.6, None), &Step::Name(None), "hmm"), Tool::Unclear);
        assert_eq!(router_tool(&read("yes", 0.95, None), &check, "Yes."), Tool::Yes);
        // A name must be words heard, and never a word that gives or corrects it.
        assert_eq!(router_tool(&read("name", 0.9, Some("Muhammad")), &check, "No, call me Muhammad."), Tool::Name("Muhammad".into()));
        assert_eq!(router_tool(&read("name", 0.9, Some("Pronounced Muhammad")), &check, "It's pronounced Muhammad"), Tool::Unclear);
        assert_eq!(router_tool(&read("name", 0.9, Some("Muhammad")), &check, "It's pronounced Muhammad"), Tool::Name("Muhammad".into()));
        assert_eq!(router_tool(&read("name", 0.9, Some("Sam")), &check, "No, it's Jordan."), Tool::Unclear);
        assert_eq!(router_tool(&read("name", 0.9, None), &Step::Name(None), "Um."), Tool::Unclear);
        // The name being checked, said again, is a yes only when sure.
        assert_eq!(router_tool(&read("name", 0.9, Some("Jordan")), &check, "Jordan."), Tool::Yes);
        assert_eq!(router_tool(&read("name", 0.5, Some("Jordan")), &check, "Jordan."), Tool::Unclear);
        assert_eq!(router_tool(&read("ask_cost", 0.9, None), &check, "what does it cost"), Tool::Answer(Topic::Cost));
    }
}

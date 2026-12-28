//! Settings by voice (plan part M): "what are my settings?" lists them in the bar with their
//! values, and "turn on spoken replies", "don't start with my computer" and the like change
//! them. No menu.
//!
//! The window owns the settings (main.rs): it publishes a copy here whenever they change, and
//! takes the changes asked for by voice from here, saves them and puts them into effect.

use crate::config::Config;
use std::sync::Mutex;

/// What the bar needs to read the settings out.
#[derive(Clone, Default)]
struct View {
    speak_replies: bool,
    takeover: bool,
    start_with_computer: bool,
}

static VIEW: Mutex<Option<View>> = Mutex::new(None);

/// Called by the window whenever the settings change.
pub fn publish(cfg: &Config) {
    let view = View { speak_replies: cfg.speak_replies, takeover: !cfg.no_takeover, start_with_computer: !cfg.autostart_off };
    if let Ok(mut v) = VIEW.lock() {
        *v = Some(view);
    }
}

fn view() -> View {
    VIEW.lock().ok().and_then(|v| v.clone()).unwrap_or_default()
}

/// A change asked for by voice.
#[derive(Clone, PartialEq, Eq, Debug)]
pub enum Change {
    SpeakReplies(bool),
    Takeover(bool),
    ShareUsage(bool),
    /// Start Panoram when the computer starts (autostart.rs).
    StartWithComputer(bool),
    /// The language Pano speaks (lang/mod.rs code).
    Language(&'static str),
}

impl Change {
    /// Whether the engine starts again for it (with [`restart_line`]).
    pub fn restarts(&self) -> bool {
        matches!(self, Change::Language(_))
    }
}

/// Said by the engine that takes over after a change that restarts it.
pub fn restart_line(c: &Change) -> Option<String> {
    match c {
        Change::Language(code) => crate::lang::by_code(code).map(|l| format!("Okay, I'll speak {} from now on.", l.own_name)),
        _ => None,
    }
}

static CHANGES: Mutex<Vec<Change>> = Mutex::new(Vec::new());

fn queue(c: Change) {
    if let Ok(mut q) = CHANGES.lock() {
        q.push(c);
    }
}

/// For the window: the changes asked for since it last looked.
/// Saves the language picked at setup (engine.rs `offer_language`).
pub fn save_language(code: &'static str) {
    queue(Change::Language(code));
}

pub fn take_changes() -> Vec<Change> {
    CHANGES.lock().map(|mut q| std::mem::take(&mut *q)).unwrap_or_default()
}

/// What was said, without punctuation, filler or Pano's name.
fn phrase(text: &str) -> String {
    let lower = text.to_lowercase().replace('\u{2019}', "'");
    const FILLER: &[&str] = &[
        "hey", "pano", "panno", "panoram", "panorama", "please", "can", "could", "would", "you", "now", "ok",
        "okay", "just", "so", "um", "uh", "show", "me", "tell", "open", "read", "list", "go", "to", "let's",
        "lets", "see",
    ];
    lower
        .split(|c: char| !(c.is_alphanumeric() || c == '\''))
        .filter(|w| !w.is_empty() && !FILLER.contains(w))
        .collect::<Vec<_>>()
        .join(" ")
}

/// "What are my settings?", "open settings", "settings".
pub fn wants_list(text: &str) -> bool {
    matches!(
        phrase(text).as_str(),
        "settings" | "my settings" | "the settings" | "your settings" | "what are my settings"
            | "what are the settings" | "what are your settings" | "what settings are there"
            | "what settings do i have" | "what settings are on" | "settings please"
    )
}

/// "Advanced settings", "show the advanced settings".
pub fn wants_advanced(text: &str) -> bool {
    matches!(
        phrase(text).as_str(),
        "advanced settings" | "the advanced settings" | "my advanced settings" | "advanced"
            | "what are the advanced settings" | "what are my advanced settings" | "more settings"
    )
}

fn on_off(on: bool) -> &'static str {
    if on {
        "on"
    } else {
        "off"
    }
}

fn service() -> String {
    if let Some(own) = crate::own_ai::service_line(&crate::config::Config::load()) {
        return own;
    }
    if crate::account::is_signed_in() {
        "Projord's AI, with your Projord account".into()
    } else {
        "Projord's AI, waiting for your Projord account".into()
    }
}

/// The settings as bullet points, with what to say to change them.
pub fn list() -> String {
    let v = view();
    let training = if !crate::tester::joined() {
        "not joined"
    } else if crate::tester::paused() || crate::tester::account_held() {
        "joined, paused"
    } else {
        "joined"
    };
    format!(
        "Your settings:\n\
         \u{2022} Spoken replies: {}\n\
         \u{2022} Stop when you use the keyboard or mouse: {}\n\
         \u{2022} Start with your computer: {}\n\
         \u{2022} AI service: {}\n\
         \u{2022} Training Program: {training}\n\
         You can change any of these just by asking. Which models I use is in the advanced settings.",
        on_off(v.speak_replies),
        on_off(v.takeover),
        on_off(v.start_with_computer),
        service(),
    )
}

/// The advanced settings: which models do the work.
pub fn advanced() -> String {
    format!("Advanced settings:\n\u{2022} AI service: {}\n\u{2022} {PROJORD_MODELS}", service())
}

/// Ways of naming "start Panoram when the computer starts", after "the" or "my" is dropped.
const START_WITH: &[&str] = &[
    "start with my computer", "start with the computer", "start with computer", "starting with my computer",
    "starting with the computer", "start when my computer starts", "start when the computer starts",
    "start when i turn on my computer", "start on startup", "start at startup", "start at login",
    "start with windows", "start with my mac", "starting with windows", "start automatically",
    "starting automatically", "open when my computer starts", "launch at login", "launch on startup",
];

/// The change in what was said, if it's one. Whole phrases only, so "turn off dark mode" or "use
/// Chrome" still go to the AI.
pub fn change(text: &str) -> Option<Change> {
    let p = phrase(text);
    // "Don't start with my computer" / "start with my computer".
    for (lead, on) in [("don't ", false), ("dont ", false), ("do not ", false), ("stop ", false), ("", true)] {
        if let Some(r) = p.strip_prefix(lead) {
            if START_WITH.contains(&r.trim_start_matches("the ").trim_start_matches("my ")) {
                return Some(Change::StartWithComputer(on));
            }
        }
    }
    let (on, rest) = if let Some(r) = p.strip_prefix("turn on ").or(p.strip_prefix("switch on ")).or(p.strip_prefix("enable ")) {
        (true, r)
    } else if let Some(r) = p.strip_prefix("turn off ").or(p.strip_prefix("switch off ")).or(p.strip_prefix("disable ")) {
        (false, r)
    } else if let Some(r) = p.strip_suffix(" on") {
        (true, r.trim_start_matches("turn ").trim_start_matches("switch "))
    } else if let Some(r) = p.strip_suffix(" off") {
        (false, r.trim_start_matches("turn ").trim_start_matches("switch "))
    } else {
        return None;
    };
    let rest = rest.trim_start_matches("the ").trim_start_matches("my ");
    match rest {
        "spoken replies" | "speak replies" | "speaking replies" | "voice replies" | "voice" | "speech" => {
            Some(Change::SpeakReplies(on))
        }
        "stop when i use the keyboard or mouse" | "stop when i use the keyboard" | "stop when i use the mouse"
        | "taking over" | "take over" | "takeover" => Some(Change::Takeover(on)),
        "share usage data" | "sharing usage data" | "usage data" | "usage sharing" | "share usage data with projord" => {
            Some(Change::ShareUsage(on))
        }
        r if START_WITH.contains(&r) => Some(Change::StartWithComputer(on)),
        _ => None,
    }
}

/// Puts a change through: queued for the window to save and apply. Returns what to say, and
/// whether it went through.
pub fn ask(c: Change) -> (String, bool) {
    let said = match &c {
        Change::SpeakReplies(on) => format!("Spoken replies are {}.", on_off(*on)),
        Change::Takeover(true) => "On: pressing a key or clicking stops what I'm doing, so you can take over.".to_string(),
        Change::Takeover(false) => "Off: I'll keep going when you use the keyboard or mouse. You can still tell me to stop anytime.".to_string(),
        // Usage data is part of the Training Program since Dec 23, 2026: joining is its switch.
        Change::ShareUsage(on) => return (usage_line(*on, crate::tester::joined()), false),
        Change::StartWithComputer(true) => "On: I'll start when you sign in to your computer.".to_string(),
        Change::StartWithComputer(false) => {
            "Off: I won't start with your computer anymore. Open me yourself whenever you want me.".to_string()
        }
        // Said by the engine that takes over (main.rs), once it's running.
        c => restart_line(c).unwrap_or_default(),
    };
    queue(c);
    (said, true)
}

/// Said when asked to turn usage data on or off: it's part of the Training Program now.
fn usage_line(on: bool, member: bool) -> String {
    match (on, member) {
        (_, true) => "Usage data is part of the Training Program now, and you're in it. To stop sharing it, pause recording or leave the Training Program.",
        (true, false) => "Usage data is part of the Training Program now. If you'd like to share it, ask me to join the Training Program.",
        (false, false) => "Usage data is part of the Training Program now, and you're not in it, so I don't send any.",
    }
    .to_string()
}

/// Said when asked which models there are: Projord picks one for each request.
const PROJORD_MODELS: &str = "Models: Projord picks one for each request, by how hard it is.";

/// Saves a change in the settings. Returns whether the AI engine must restart for it.
pub fn apply(cfg: &mut Config, c: &Change) -> bool {
    match *c {
        Change::SpeakReplies(on) => {
            crate::voice::set_enabled(on);
            cfg.speak_replies = on;
        }
        Change::Takeover(on) => {
            crate::takeover::set_enabled(on);
            cfg.no_takeover = !on;
        }
        // Never queued: usage data is part of the Training Program (see `ask`).
        Change::ShareUsage(_) => {}
        Change::StartWithComputer(on) => {
            cfg.autostart_off = !on;
            if let Err(e) = crate::autostart::set(on) {
                crate::logs::append("settings", &format!("couldn't change starting with the computer: {e:#}"));
            }
        }
        Change::Language(code) => {
            let restart = cfg.language != code;
            cfg.language = code.to_string();
            crate::lang::set(code);
            // One of the new language's voices, a man's if the last was a man's.
            cfg.voice = crate::voices::for_language(&cfg.voice).to_string();
            crate::voice::set_voice(&cfg.voice);
            return restart;
        }
    }
    false
}

/// "What models are there?", "which models can I use?"
pub fn wants_models(text: &str) -> bool {
    matches!(
        phrase(text).as_str(),
        "models" | "the models" | "what models are there" | "which models are there" | "what models can i use"
            | "which models can i use" | "available models" | "the available models" | "what models do you have"
            | "which models do you have" | "what are the models" | "what models" | "which models"
            | "what other models are there"
    )
}

/// For "what models are there?".
pub fn models_text() -> String {
    PROJORD_MODELS.to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hears_settings_requests() {
        assert!(wants_list("What are my settings?"));
        assert!(wants_list("Pano, open settings."));
        assert!(wants_list("Settings."));
        assert!(!wants_list("Open Chrome settings."));
        assert!(wants_advanced("Show me the advanced settings."));
    }

    #[test]
    fn hears_changes() {
        assert_eq!(change("Turn off spoken replies."), Some(Change::SpeakReplies(false)));
        assert_eq!(change("Spoken replies on, please."), Some(Change::SpeakReplies(true)));
        assert_eq!(change("Turn on share usage data"), Some(Change::ShareUsage(true)));
        // Heard, but nothing changes: joining the Training Program is the switch.
        for (on, member) in [(true, false), (false, false), (true, true), (false, true)] {
            assert!(usage_line(on, member).contains("Training Program"));
        }
        assert_eq!(change("Don't start with my computer."), Some(Change::StartWithComputer(false)));
        assert_eq!(change("Turn off start with my computer"), Some(Change::StartWithComputer(false)));
        assert_eq!(change("Start with my computer."), Some(Change::StartWithComputer(true)));
        assert_eq!(change("Pano, start automatically"), Some(Change::StartWithComputer(true)));
        assert_eq!(change("Start my computer"), None);
        assert_eq!(change("Turn off taking over."), Some(Change::Takeover(false)));
        assert_eq!(change("Turn off dark mode."), None);
        assert_eq!(change("Use Chrome."), None);
        assert_eq!(change("Use OpenAI instead."), None);
        assert_eq!(change("Switch to the next tab"), None);
        assert_eq!(change("Turn on the lights in Minecraft"), None);
    }

    #[test]
    fn hears_model_questions() {
        assert!(wants_models("What models are there?"));
        assert_eq!(models_text(), PROJORD_MODELS);
    }

    #[test]
    fn lists_with_values() {
        let mut cfg = Config::default();
        cfg.speak_replies = true;
        publish(&cfg);
        let l = list();
        assert!(l.contains("Spoken replies: on"), "{l}");
        assert!(l.contains("AI service: Projord's AI"), "{l}");
        assert!(advanced().contains(PROJORD_MODELS));
        assert!(ask(Change::SpeakReplies(false)).1);
        let _ = take_changes();
    }
}

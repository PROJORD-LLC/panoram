//! Settings by voice (plan part M): "what are my settings?" lists them in the bar with their
//! values, and "turn on spoken replies", "use OpenAI" and the like change them. No menu.
//!
//! The window owns the settings (main.rs): it publishes a copy here whenever they change, and
//! takes the changes asked for by voice from here, saves them and puts them into effect.

use crate::config::{Config, Provider};
use std::sync::Mutex;

/// What the bar needs to read the settings out.
#[derive(Clone, Default)]
struct View {
    speak_replies: bool,
    widget_sounds: bool,
    takeover: bool,
    start_with_computer: bool,
    provider: Option<Provider>,
    /// Projord's AI, with the Projord account (projord.rs).
    projord: bool,
    /// Services that can be switched to: a key is saved, or a local model was found.
    connected: Vec<Provider>,
    agent_model: String,
    fast_model: Option<String>,
    router_model: String,
    local_url: String,
}

static VIEW: Mutex<Option<View>> = Mutex::new(None);

/// Called by the window whenever the settings change.
pub fn publish(cfg: &Config) {
    let s = cfg.run_settings();
    let connected = [Provider::Anthropic, Provider::OpenAI, Provider::Gemini, Provider::OpenRouter, Provider::Local]
        .into_iter()
        .filter(|p| match p {
            Provider::Local => !cfg.local_url.trim().is_empty(),
            p => cfg.keys.get(p).is_some_and(|k| !k.trim().is_empty()),
        })
        .collect();
    let view = View {
        speak_replies: cfg.speak_replies,
        widget_sounds: !cfg.widget_sounds_off,
        takeover: !cfg.no_takeover,
        start_with_computer: !cfg.autostart_off,
        provider: cfg.own_connected().then_some(cfg.provider).or_else(|| s.projord.then_some(s.provider)),
        projord: s.projord,
        connected,
        agent_model: s.agent_model,
        fast_model: s.fast_model,
        router_model: s.router_model,
        local_url: cfg.local_url.trim().to_string(),
    };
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
    Provider(Provider),
    /// A model by name: for tasks, or (`tasks` false) for understanding what was said.
    Model { tasks: bool, id: String },
    /// Back to the service's usual models.
    DefaultModels,
    /// The language Pano speaks (lang/mod.rs code).
    Language(&'static str),
    /// Widgets' sounds, for every widget at once ("mute the game").
    WidgetSounds(bool),
}

impl Change {
    /// Whether the engine starts again for it (with [`restart_line`]).
    pub fn restarts(&self) -> bool {
        matches!(self, Change::Provider(_) | Change::Model { .. } | Change::DefaultModels | Change::Language(_))
    }
}

/// Said by the engine that takes over after a change that restarts it.
pub fn restart_line(c: &Change) -> Option<String> {
    match c {
        Change::Provider(p) => Some(switched_line(*p)),
        Change::Model { tasks: true, id } => Some(format!("Now using {id} for tasks.")),
        Change::Model { tasks: false, id } => Some(format!("Now using {id} to understand what you say.")),
        Change::DefaultModels => Some("Back to the usual models.".to_string()),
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

fn service(v: &View) -> String {
    if v.projord {
        return "Projord's AI, with your Projord account".to_string();
    }
    match v.provider {
        Some(Provider::Local) => "a model on this computer".to_string(),
        Some(p) => p.label().to_string(),
        None => "none connected".to_string(),
    }
}

/// The settings as bullet points, with what to say to change them.
pub fn list() -> String {
    let v = view();
    let training = if !crate::tester::joined() {
        "not joined"
    } else if crate::tester::paused() {
        "joined, paused"
    } else {
        "joined"
    };
    format!(
        "Your settings:\n\
         \u{2022} Spoken replies: {}\n\
         \u{2022} Game sounds: {}\n\
         \u{2022} Stop when you use the keyboard or mouse: {}\n\
         \u{2022} Start with your computer: {}\n\
         \u{2022} AI service: {}\n\
         \u{2022} Training Program: {training}\n\
         You can change any of these just by asking. Which models I use is in the advanced settings.",
        on_off(v.speak_replies),
        on_off(v.widget_sounds),
        on_off(v.takeover),
        on_off(v.start_with_computer),
        service(&v),
    )
}

/// The advanced settings: which models do the work.
pub fn advanced() -> String {
    let v = view();
    let mut lines = vec!["Advanced settings:".to_string()];
    lines.push(format!("\u{2022} AI service: {}", service(&v)));
    if v.provider == Some(Provider::Local) {
        lines.push(format!("\u{2022} Model server: {}", v.local_url));
        lines.push(format!("\u{2022} Model: {}", if v.agent_model.is_empty() { "the one it has loaded" } else { &v.agent_model }));
    } else if v.projord {
        lines.push("\u{2022} Models: Projord picks one for each request, by how hard it is".to_string());
    } else if v.provider.is_some() {
        match &v.fast_model {
            Some(fast) => {
                lines.push(format!("\u{2022} Model for quick tasks: {fast}"));
                lines.push(format!("\u{2022} Model for longer tasks: {}", v.agent_model));
            }
            None => lines.push(format!("\u{2022} Model for tasks: {}", v.agent_model)),
        }
        lines.push(format!("\u{2022} Model for understanding what you said: {}", v.router_model));
        if !v.projord {
            lines.push("I can list the other models if you'd like to change one.".to_string());
        }
    }
    let others: Vec<String> = v.connected.iter().filter(|p| Some(**p) != v.provider).map(|p| switch_name(*p)).collect();
    if !others.is_empty() {
        lines.push(format!("You can also switch to {}.", join_or(&others)));
    }
    lines.join("\n")
}

fn switch_name(p: Provider) -> String {
    match p {
        Provider::Local => "the model on this computer".to_string(),
        p => p.label().to_string(),
    }
}

fn join_or(items: &[String]) -> String {
    match items {
        [] => String::new(),
        [one] => one.clone(),
        [rest @ .., last] => format!("{} or {last}", rest.join(", ")),
    }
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
    // "Mute the game" / "unmute game sounds": every widget's sounds, one setting.
    for (lead, on) in [("unmute ", true), ("mute ", false)] {
        if let Some(r) = p.strip_prefix(lead) {
            let r = r.trim_start_matches("the ").trim_start_matches("my ");
            if matches!(r, "game" | "games" | "game sounds" | "game sound" | "widget sounds" | "the games") {
                return Some(Change::WidgetSounds(on));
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
        return switch(&p);
    };
    let rest = rest.trim_start_matches("the ").trim_start_matches("my ");
    match rest {
        "spoken replies" | "speak replies" | "speaking replies" | "voice replies" | "voice" | "speech" => {
            Some(Change::SpeakReplies(on))
        }
        "game sounds" | "game sound" | "sounds in games" | "widget sounds" | "game sound effects" => Some(Change::WidgetSounds(on)),
        "stop when i use the keyboard or mouse" | "stop when i use the keyboard" | "stop when i use the mouse"
        | "taking over" | "take over" | "takeover" => Some(Change::Takeover(on)),
        "share usage data" | "sharing usage data" | "usage data" | "usage sharing" | "share usage data with projord" => {
            Some(Change::ShareUsage(on))
        }
        r if START_WITH.contains(&r) => Some(Change::StartWithComputer(on)),
        _ => None,
    }
}

/// "Use OpenAI", "switch to Gemini", "use the model on this computer": only to a service that's
/// already connected.
fn switch(p: &str) -> Option<Change> {
    let rest = p
        // ("to" is filler: "switch to Gemini" reads "switch gemini".)
        .strip_prefix("use ")
        .or(p.strip_prefix("change the ai service "))
        .or(p.strip_prefix("change ai service "))
        .or(p.strip_prefix("switch the ai service "))
        .or(p.strip_prefix("switch ai service "))
        .or(p.strip_prefix("switch "))
        .or(p.strip_prefix("change "))?;
    let rest = rest.trim_end_matches(" instead").trim_start_matches("the ");
    let target = match rest {
        "anthropic" | "claude" => Provider::Anthropic,
        "openai" | "open ai" | "chatgpt" | "chat gpt" | "gpt" => Provider::OpenAI,
        "gemini" | "google" | "google gemini" => Provider::Gemini,
        "openrouter" | "open router" => Provider::OpenRouter,
        "model on this computer" | "local model" | "computer's model" | "model on my computer" | "ollama" => Provider::Local,
        _ => return None,
    };
    Some(Change::Provider(target))
}

/// Whether a service can be switched to without connecting it first.
pub fn is_connected(p: Provider) -> bool {
    view().connected.contains(&p)
}

/// "Connect OpenAI", "add an API key", "connect a different AI": `Some(Some(service))` when one is
/// named, `Some(None)` to choose.
pub fn wants_connect(text: &str) -> Option<Option<Provider>> {
    let p = phrase(text);
    let rest = p
        .strip_prefix("connect ")
        .or(p.strip_prefix("add "))
        .or(p.strip_prefix("set up "))
        .or(p.strip_prefix("change "))?;
    let rest = rest.trim_start_matches("a ").trim_start_matches("an ").trim_start_matches("another ").trim_start_matches("my ");
    let named = match rest.trim_end_matches(" key").trim_end_matches(" api") {
        "anthropic" | "claude" | "anthropic api" | "claude api" => Some(Provider::Anthropic),
        "openai" | "open ai" | "chatgpt" | "chat gpt" | "openai api" => Some(Provider::OpenAI),
        "gemini" | "google gemini" | "google" | "gemini api" => Some(Provider::Gemini),
        "openrouter" | "open router" => Some(Provider::OpenRouter),
        "local model" | "model on this computer" | "model on my computer" => Some(Provider::Local),
        _ => None,
    };
    if named.is_some() {
        // "Change to Gemini" is a switch (`change`), not connecting it again.
        return (!p.starts_with("change ")).then_some(named);
    }
    matches!(
        rest,
        "api key" | "key" | "new key" | "different ai" | "different ai service" | "new ai" | "ai service"
            | "new ai service" | "other ai" | "different service" | "the ai service" | "ai"
    )
    .then_some(None)
}

/// Puts a change through: queued for the window to save and apply. Returns what to say, and
/// whether it went through.
pub fn ask(c: Change) -> (String, bool) {
    let v = view();
    let said = match &c {
        Change::SpeakReplies(on) => format!("Spoken replies are {}.", on_off(*on)),
        Change::WidgetSounds(on) => format!("Game sounds are {}.", on_off(*on)),
        Change::Takeover(true) => "On: pressing a key or clicking stops what I'm doing, so you can take over.".to_string(),
        Change::Takeover(false) => "Off: I'll keep going when you use the keyboard or mouse. You can still tell me to stop anytime.".to_string(),
        // Usage data is part of the Training Program since Dec 23, 2026: joining is its switch.
        Change::ShareUsage(on) => return (usage_line(*on, crate::tester::joined()), false),
        Change::StartWithComputer(true) => "On: I'll start when you sign in to your computer.".to_string(),
        Change::StartWithComputer(false) => {
            "Off: I won't start with your computer anymore. Open me yourself whenever you want me.".to_string()
        }
        // Projord picks the models for its AI.
        Change::Model { .. } | Change::DefaultModels if v.projord => {
            return (PROJORD_MODELS.to_string(), false);
        }
        Change::Provider(p) if v.provider == Some(*p) && !v.projord => {
            return (format!("I'm already using {}.", switch_name(*p)), false);
        }
        Change::Model { tasks: true, id } if *id == v.agent_model && v.fast_model.is_none() => {
            return (format!("I'm already using {id} for tasks."), false);
        }
        Change::Model { tasks: false, id } if *id == v.router_model => {
            return (format!("I'm already using {id} to understand what you say."), false);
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

/// Said when asked to change a model on Projord's AI.
const PROJORD_MODELS: &str = "Projord picks the model for its AI. If you'd like to choose, you can connect your own AI.";

/// Said by the new engine after switching AI service.
pub fn switched_line(p: Provider) -> String {
    format!("Now using {}.", switch_name(p))
}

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
        Change::WidgetSounds(on) => {
            crate::game_sound::set_muted(!on);
            cfg.widget_sounds_off = !on;
        }
        // Never queued: usage data is part of the Training Program (see `ask`).
        Change::ShareUsage(_) => {}
        Change::StartWithComputer(on) => {
            cfg.autostart_off = !on;
            if let Err(e) = crate::autostart::set(on) {
                crate::logs::append("settings", &format!("couldn't change starting with the computer: {e:#}"));
            }
        }
        Change::Provider(p) => {
            let restart = cfg.provider != p;
            cfg.provider = p;
            return restart;
        }
        Change::Model { tasks, ref id } => {
            let models = if tasks { &mut cfg.agent_models } else { &mut cfg.router_models };
            models.insert(cfg.provider, id.clone());
            return true;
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
        Change::DefaultModels => {
            cfg.agent_models.remove(&cfg.provider);
            cfg.router_models.remove(&cfg.provider);
            return true;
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

/// A spoken model name, made comparable with model ids: "Claude Sonnet 5.5" and
/// "claude-sonnet-5-5" both read "claudesonnet55".
fn squash(text: &str) -> String {
    const NUMBERS: [&str; 11] = ["zero", "one", "two", "three", "four", "five", "six", "seven", "eight", "nine", "ten"];
    text.to_lowercase()
        .split(|c: char| !c.is_alphanumeric())
        .filter(|w| !w.is_empty() && *w != "point" && *w != "dot")
        .map(|w| NUMBERS.iter().position(|n| *n == w).map_or(w.to_string(), |i| i.to_string()))
        .collect()
}

/// The model in `list` that `spoken` names: the same name, else the newest whose name holds it.
pub fn find_model(list: &[String], spoken: &str) -> Option<String> {
    let want = squash(spoken);
    if want.len() < 3 {
        return None;
    }
    // OpenRouter's ids start with the maker: "anthropic/claude-sonnet-5.5".
    let name = |id: &str| squash(id.rsplit('/').next().unwrap_or(id));
    list.iter()
        .find(|id| squash(id) == want || name(id) == want)
        .or_else(|| list.iter().find(|id| name(id).contains(&want)))
        .cloned()
}

/// "Use Claude Sonnet 5.5", "switch to GPT 6.1 Terra for understanding", "use the usual
/// models": a model change, if the name is one of `list` (the service's models).
pub fn model_change(text: &str, list: Option<&[String]>) -> Option<Change> {
    let p = phrase(text);
    let rest = p
        .strip_prefix("use ")
        .or(p.strip_prefix("switch model "))
        .or(p.strip_prefix("change model "))
        .or(p.strip_prefix("switch "))
        .or(p.strip_prefix("change "))?;
    let rest = rest.trim_start_matches("the ").trim_end_matches(" instead");
    if matches!(rest, "default models" | "usual models" | "default model" | "usual model" | "normal models") {
        return Some(Change::DefaultModels);
    }
    let (name, tasks) = match rest.split_once(" for ") {
        Some((name, role)) if role.starts_with("understanding") || role.starts_with("listening") || role.starts_with("routing") => {
            (name, false)
        }
        Some((name, _)) => (name, true),
        None => (rest, true),
    };
    let name = name.trim_end_matches(" model").trim_start_matches("model ");
    let id = find_model(list?, name)?;
    Some(Change::Model { tasks, id })
}

/// The service's models, for "what models are there?". `list` is `None` until it's fetched.
pub fn models_text(list: Option<&[String]>) -> String {
    models_text_in(&view(), list)
}

fn models_text_in(v: &View, list: Option<&[String]>) -> String {
    // On Projord's AI there's no list to pick from: Projord picks for each request.
    if v.projord {
        return PROJORD_MODELS.to_string();
    }
    let Some(list) = list.filter(|l| !l.is_empty()) else {
        return format!("I couldn't get the list of models from {} yet. Try again in a moment.", service(v));
    };
    const SHOWN: usize = 8;
    let mut lines = vec![format!("Models from {}:", service(v))];
    for id in list.iter().take(SHOWN) {
        let mut uses = Vec::new();
        if *id == v.agent_model || v.fast_model.as_deref() == Some(id.as_str()) {
            uses.push("tasks");
        }
        if *id == v.router_model {
            uses.push("understanding what you say");
        }
        lines.push(if uses.is_empty() {
            format!("\u{2022} {id}")
        } else {
            format!("\u{2022} {id} (in use for {})", uses.join(" and "))
        });
    }
    if list.len() > SHOWN {
        lines.push(format!("and {} more.", list.len() - SHOWN));
    }
    lines.push("Tell me which one you'd like for tasks, or for understanding what you say.".to_string());
    lines.join("\n")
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
        assert_eq!(change("mute the game"), Some(Change::WidgetSounds(false)));
        assert_eq!(change("unmute the game"), Some(Change::WidgetSounds(true)));
        assert_eq!(change("turn off game sounds"), Some(Change::WidgetSounds(false)));
        assert_eq!(change("mute spotify"), None);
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
        assert_eq!(change("Use OpenAI instead."), Some(Change::Provider(Provider::OpenAI)));
        assert_eq!(change("Switch to Gemini."), Some(Change::Provider(Provider::Gemini)));
        assert_eq!(change("Turn off dark mode."), None);
        assert_eq!(change("Use Chrome."), None);
        assert_eq!(change("Change the AI service to Claude"), Some(Change::Provider(Provider::Anthropic)));
        assert_eq!(change("Switch to the local model"), Some(Change::Provider(Provider::Local)));
        assert_eq!(change("Switch to the next tab"), None);
        assert_eq!(wants_connect("Connect OpenAI."), Some(Some(Provider::OpenAI)));
        assert_eq!(wants_connect("Add my Gemini key"), Some(Some(Provider::Gemini)));
        assert_eq!(wants_connect("Add an API key."), Some(None));
        assert_eq!(wants_connect("Connect a different AI."), Some(None));
        assert_eq!(wants_connect("Connect to Wi-Fi"), None);
        assert_eq!(wants_connect("Add a new slide"), None);
        assert_eq!(wants_connect("Change to Gemini"), None);
        assert_eq!(wants_connect("Change the AI service"), Some(None));
        assert_eq!(change("Turn on the lights in Minecraft"), None);
    }

    #[test]
    fn projords_ai_offers_no_model_choice() {
        let list = vec!["claude-sonnet-5-5".to_string()];
        let projord = View { projord: true, ..Default::default() };
        assert_eq!(models_text_in(&projord, Some(&list)), PROJORD_MODELS);
        assert_ne!(models_text_in(&View::default(), Some(&list)), PROJORD_MODELS);
    }

    #[test]
    fn finds_models_by_spoken_name() {
        let list: Vec<String> = ["claude-opus-5-5", "claude-sonnet-5-5", "claude-haiku-5-5"].map(String::from).to_vec();
        assert_eq!(find_model(&list, "Claude Sonnet 5.5").as_deref(), Some("claude-sonnet-5-5"));
        assert_eq!(find_model(&list, "sonnet five point five").as_deref(), Some("claude-sonnet-5-5"));
        assert_eq!(find_model(&list, "Chrome"), None);
        assert_eq!(
            model_change("Use Claude Haiku 5.5 for understanding.", Some(&list)),
            Some(Change::Model { tasks: false, id: "claude-haiku-5-5".into() })
        );
        assert_eq!(
            model_change("Switch to Opus 5.5", Some(&list)),
            Some(Change::Model { tasks: true, id: "claude-opus-5-5".into() })
        );
        assert_eq!(model_change("Use the usual models.", Some(&list)), Some(Change::DefaultModels));
        assert_eq!(model_change("Use Chrome to open Gmail", Some(&list)), None);
        let routed: Vec<String> = vec!["anthropic/claude-sonnet-5.5".into()];
        assert_eq!(find_model(&routed, "Claude Sonnet 5.5").as_deref(), Some("anthropic/claude-sonnet-5.5"));
        assert!(wants_models("What models are there?"));
    }

    #[test]
    fn lists_with_values() {
        let mut cfg = Config::default();
        cfg.speak_replies = true;
        cfg.provider = Provider::Gemini;
        cfg.keys.insert(Provider::Gemini, "AIza-test".into());
        cfg.keys.insert(Provider::OpenAI, "sk-test".into());
        publish(&cfg);
        let l = list();
        assert!(l.contains("Spoken replies: on"), "{l}");
        assert!(l.contains("AI service: Google Gemini"), "{l}");
        let a = advanced();
        assert!(a.contains("OpenAI"), "{a}");
        assert!(is_connected(Provider::OpenAI) && !is_connected(Provider::Anthropic));
        assert!(!ask(Change::Provider(Provider::Gemini)).1, "already in use");
        assert!(ask(Change::Provider(Provider::OpenAI)).1);
        let _ = take_changes();
    }
}

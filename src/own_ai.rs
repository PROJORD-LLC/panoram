//! The person's own AI, beside Projord's (owner, Dec 28, 2026): a key from Anthropic, OpenAI,
//! Google or OpenRouter, or a model on this computer (local.rs). Chosen in setup right after "I
//! agree" (engine/setup.rs `ai_by_voice`) or later by voice ("use my own AI", "use Projord's AI",
//! pairing a different model on this computer).
//!
//! - **Keys** are made by the person on the service's page, copied, and taken once from the
//!   clipboard into the system's credential store (vault.rs, `api-key-<service>`), then cleared
//!   from the clipboard. A key is never said, shown, logged (logs.rs `scrub`) or put in front of
//!   any AI. config.json lists only which services have one (`stored_keys`).
//! - **Requests** go straight to the service, or to the model on this computer, in the Chat
//!   Completions format each of them speaks (Anthropic and Google through their OpenAI-compatible
//!   addresses). None of them go to Projord, so they work before the Projord account exists and
//!   before Projord confirms the agreement (gate.rs holds only Projord's hosts), and they count
//!   toward no Projord usage. Like every AI request, they wait for "I agree" (agreement.rs
//!   `require`), and stop again whenever Projord turns the agreement down until it's agreed anew.
//! - **The Projord account keeps which AI** is chosen (account_settings.rs `ai`: projord,
//!   anthropic, openai, google, openrouter or local), changeable there; the key and the model's
//!   address stay on this computer.
//! - **Training:** the steps an own AI chose are labelled `pano:own:<service>:<model>` (actor.rs),
//!   which Projord's trainer leaves out.

use crate::config::{Config, RunSettings};
use anyhow::{anyhow, bail, Result};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::sync::Mutex;
use std::time::Duration;

/// Whose AI service it is.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    Anthropic,
    OpenAI,
    Google,
    OpenRouter,
    /// A model on this computer (local.rs).
    Local,
}

impl Kind {
    pub const KEYS: [Kind; 4] = [Kind::Anthropic, Kind::OpenAI, Kind::Google, Kind::OpenRouter];

    /// As the Projord account and the actor labels name it.
    pub fn id(self) -> &'static str {
        match self {
            Kind::Anthropic => "anthropic",
            Kind::OpenAI => "openai",
            Kind::Google => "google",
            Kind::OpenRouter => "openrouter",
            Kind::Local => "local",
        }
    }

    pub fn from_id(id: &str) -> Option<Kind> {
        [Kind::Anthropic, Kind::OpenAI, Kind::Google, Kind::OpenRouter, Kind::Local].into_iter().find(|k| k.id() == id)
    }

    /// The service's name as Pano says it.
    pub fn name(self) -> &'static str {
        match self {
            Kind::Anthropic => "Anthropic",
            Kind::OpenAI => "OpenAI",
            Kind::Google => "Google",
            Kind::OpenRouter => "OpenRouter",
            Kind::Local => "this computer",
        }
    }

    /// How config.json's `stored_keys` lists it (the names version 0.5.2 used too).
    pub fn stored_name(self) -> &'static str {
        match self {
            Kind::Anthropic => "Anthropic",
            Kind::OpenAI => "OpenAI",
            Kind::Google => "Gemini",
            Kind::OpenRouter => "OpenRouter",
            Kind::Local => "",
        }
    }

    pub fn from_stored_name(name: &str) -> Option<Kind> {
        Kind::KEYS.into_iter().find(|k| k.stored_name() == name)
    }

    /// The credential store entry its key is kept under.
    pub fn entry(self) -> &'static str {
        match self {
            Kind::Anthropic => "api-key-anthropic",
            Kind::OpenAI => "api-key-openai",
            Kind::Google => "api-key-gemini",
            Kind::OpenRouter => "api-key-openrouter",
            Kind::Local => "",
        }
    }

    /// The service's OpenAI-compatible address, without a trailing slash.
    pub fn base(self) -> &'static str {
        match self {
            Kind::Anthropic => "https://api.anthropic.com/v1",
            Kind::OpenAI => "https://api.openai.com/v1",
            Kind::Google => "https://generativelanguage.googleapis.com/v1beta/openai",
            Kind::OpenRouter => "https://openrouter.ai/api/v1",
            Kind::Local => "",
        }
    }

    /// The models asked for: (for complex requests and task steps, for quick ones). Each is the
    /// service's model that sees the screen and calls tools reliably, and its quicker one.
    pub fn models(self) -> (&'static str, &'static str) {
        match self {
            Kind::Anthropic => ("claude-opus-5-6", "claude-sonnet-5-6"),
            Kind::OpenAI => ("gpt-6.3-astra", "gpt-6.1-terra"),
            Kind::Google => ("gemini-4-carbon", "gemini-3.8-flash"),
            Kind::OpenRouter => ("anthropic/claude-opus-5.6", "anthropic/claude-sonnet-5.6"),
            Kind::Local => ("", ""),
        }
    }

    /// Where the person makes a key.
    pub fn key_page(self) -> &'static str {
        match self {
            Kind::Local => "",
            k => key_page_link(k)[0].1,
        }
    }

    /// Whether `key` has the shape of this service's keys (before asking the service).
    pub fn looks_like_key(self, key: &str) -> bool {
        let k = key.trim();
        if k.len() < 20 || k.len() > 300 || k.chars().any(char::is_whitespace) {
            return false;
        }
        match self {
            Kind::Anthropic => k.starts_with("sk-ant-"),
            Kind::OpenRouter => k.starts_with("sk-or-"),
            Kind::OpenAI => k.starts_with("sk-") && !k.starts_with("sk-ant-") && !k.starts_with("sk-or-"),
            Kind::Google => k.starts_with("AIza"),
            Kind::Local => false,
        }
    }
}

/// The own AI a session uses (config.rs `RunSettings::own`).
#[derive(Clone, Debug, PartialEq)]
pub struct Own {
    pub kind: Kind,
    /// The OpenAI-compatible address (`.../v1`), without a trailing slash.
    pub base: String,
    /// The model for complex requests and task steps (the paired one on this computer).
    pub model: String,
    /// The quicker model for quick requests, if the service has one.
    pub fast: Option<String>,
}

impl Config {
    /// The own AI chosen is ready to use here: its key is in the credential store, or the model on
    /// this computer is paired. Cheap (called every frame): the store isn't read.
    pub fn own_ready(&self) -> bool {
        match self.own_ai {
            None => false,
            Some(Kind::Local) => self.local_ai.is_some(),
            Some(k) => self.stored_keys.iter().any(|s| s == k.stored_name()),
        }
    }

    /// Whether this service's key is kept here.
    pub fn has_key(&self, k: Kind) -> bool {
        self.stored_keys.iter().any(|s| s == k.stored_name())
    }
}

/// The settings for the own AI chosen, or None for Projord's.
pub fn settings(cfg: &Config) -> Option<RunSettings> {
    if !cfg.own_ready() {
        return None;
    }
    let kind = cfg.own_ai?;
    let own = match kind {
        Kind::Local => {
            let p = cfg.local_ai.as_ref()?;
            Own { kind, base: p.url.trim_end_matches('/').to_string(), model: p.model.clone(), fast: None }
        }
        k => {
            let (strong, fast) = k.models();
            Own { kind: k, base: k.base().to_string(), model: strong.to_string(), fast: Some(fast.to_string()) }
        }
    };
    Some(RunSettings { model: own.model.clone(), projord: false, own: Some(own) })
}

/// Where a request to the own AI goes, and its headers. The key is read from the credential
/// store here (once a session, vault.rs), and goes only in the request's headers. A server on
/// this computer must be the program the person said yes to (local_trust.rs).
pub fn endpoint(own: &Own) -> Result<(String, Vec<(String, String)>)> {
    let url = format!("{}/chat/completions", own.base);
    let mut h = vec![("content-type".to_string(), "application/json".to_string())];
    if own.kind == Kind::Local {
        crate::local_trust::require(&url)?;
        return Ok((url, h));
    }
    let key = crate::vault::get(own.kind.entry())
        .map_err(|e| anyhow!("the credential store can't be reached ({e:?})"))?
        .ok_or_else(|| anyhow!("{}", no_key_line(own.kind)))?;
    h.push(("authorization".into(), format!("Bearer {}", key.trim())));
    if own.kind == Kind::Anthropic {
        h.push(("x-api-key".into(), key.trim().to_string()));
    }
    Ok((url, h))
}

/// A request's body as the own AI takes it: Projord's hints left out (services refuse fields they
/// don't know), the model for how hard the request is, and OpenAI's name for the length limit.
pub fn prepare(own: &Own, body: &Value) -> Value {
    let mut b = body.clone();
    if let Some(o) = b.as_object_mut() {
        o.remove("projord");
    }
    let quick = !crate::projord::hint().complex && crate::projord::hint().step == 0;
    let model = match (&own.fast, quick) {
        (Some(f), true) => f.clone(),
        _ => own.model.clone(),
    };
    if !model.is_empty() || b.get("model").is_some() {
        b["model"] = Value::String(model);
    }
    if own.kind == Kind::OpenAI {
        if let Some(o) = b.as_object_mut() {
            if let Some(m) = o.remove("max_tokens") {
                o.insert("max_completion_tokens".into(), m);
            }
        }
    }
    b
}

/// What asking the service about a key found.
#[derive(Debug, PartialEq)]
pub enum KeyCheck {
    Works,
    /// The service turned it down.
    Refused,
    /// The service couldn't be reached.
    Unreachable,
}

/// Asks the service whether the key works: its list of models (OpenRouter: its key page).
pub fn check_key(k: Kind, key: &str) -> KeyCheck {
    if crate::agreement::require().is_err() {
        return KeyCheck::Unreachable;
    }
    let key = key.trim();
    let req = if k == Kind::OpenRouter {
        crate::llm::agent().get(&format!("{}/key", k.base())).header("authorization", &format!("Bearer {key}"))
    } else if k == Kind::Anthropic {
        crate::llm::agent().get(&format!("{}/models", k.base())).header("x-api-key", key).header("anthropic-version", "2023-06-01")
    } else {
        crate::llm::agent().get(&format!("{}/models", k.base())).header("authorization", &format!("Bearer {key}"))
    };
    match crate::llm::timed(req, Duration::from_secs(20)).call() {
        Ok(r) if r.status().is_success() => KeyCheck::Works,
        Ok(r) if matches!(r.status().as_u16(), 400 | 401 | 403) => KeyCheck::Refused,
        Ok(_) | Err(_) => KeyCheck::Unreachable,
    }
}

/// Keeps a checked key in the credential store. Err when there's no store this session: the key
/// is then not kept anywhere.
pub fn keep_key(k: Kind, key: &str) -> Result<()> {
    if !crate::vault::available() {
        bail!("no credential store");
    }
    crate::vault::set(k.entry(), key.trim()).map_err(|e| anyhow!("{e:?}"))
}

/// The key is kept: it comes off the clipboard, where any program could read it. Only if the
/// clipboard still holds that key (something copied since is left alone).
pub fn forget_copied_key(key: &str) {
    let Ok(mut c) = arboard::Clipboard::new() else { return };
    if c.get_text().is_ok_and(|t| t.trim() == key.trim()) {
        let _ = c.clear();
    }
}

// --- The choice, for the window to keep -----------------------------------------------------------

/// What the person chose.
#[derive(Clone, Debug, PartialEq)]
pub enum Choice {
    Projord,
    /// A service whose key is now in the credential store.
    Key(Kind),
    /// A model on this computer, paired with a spoken yes.
    Local(crate::local::Paired),
}

/// A choice made by voice, and the line the next session says (None when it was said already).
static DELIVERED: Mutex<Vec<(Choice, Option<String>)>> = Mutex::new(Vec::new());

pub fn deliver(c: Choice, say: Option<String>) {
    if let Ok(mut d) = DELIVERED.lock() {
        d.push((c, say));
    }
}

pub fn take_delivered() -> Vec<(Choice, Option<String>)> {
    DELIVERED.lock().map(|mut d| std::mem::take(&mut *d)).unwrap_or_default()
}

/// Keeps a choice in the settings. Returns whether the AI used changed.
pub fn apply(cfg: &mut Config, c: &Choice) -> bool {
    let before = (cfg.own_ai, cfg.local_ai.clone());
    match c {
        Choice::Projord => cfg.own_ai = None,
        Choice::Key(k) => {
            if !cfg.has_key(*k) {
                cfg.stored_keys.push(k.stored_name().to_string());
            }
            cfg.own_ai = Some(*k);
        }
        Choice::Local(p) => {
            cfg.local_ai = Some(p.clone());
            cfg.own_ai = Some(Kind::Local);
        }
    }
    cfg.ai_asked = true;
    before != (cfg.own_ai, cfg.local_ai.clone())
}

/// The AI as the Projord account keeps it (account_settings.rs `ai`).
pub fn account_value(cfg: &Config) -> &'static str {
    match cfg.own_ai {
        Some(k) if cfg.own_ready() => k.id(),
        _ => "projord",
    }
}

/// The account's value, put into effect here when this computer can: Projord's AI always; an own
/// AI only when its key is kept here or a model here is paired. Returns whether anything changed.
pub fn from_account(cfg: &mut Config, value: &str) -> bool {
    let choice = match (value, Kind::from_id(value), cfg.local_ai.clone()) {
        ("projord", _, _) => Choice::Projord,
        (_, Some(Kind::Local), Some(p)) => Choice::Local(p),
        (_, Some(k), _) if k != Kind::Local && cfg.has_key(k) => Choice::Key(k),
        (v, _, _) => {
            crate::logs::append("settings", &format!("the Projord account chose the AI {v}, which isn't set up on this computer"));
            return false;
        }
    };
    apply(cfg, &choice)
}

// --- What was said --------------------------------------------------------------------------------

fn words(heard: &str) -> String {
    let lower = heard.to_lowercase().replace("'s", "s").replace('\u{2019}', "");
    let w: Vec<&str> = lower.split(|c: char| !c.is_alphanumeric()).filter(|w| !w.is_empty()).collect();
    format!(" {} ", w.join(" "))
}

fn has(w: &str, list: &[&str]) -> bool {
    list.iter().any(|p| w.contains(&format!(" {p} ")))
}

const PROJORD: &[&str] = &["projord", "projords", "pro jord", "progord", "pro george", "projor", "pro jor", "pro jords"];

/// The service named, if any: "Claude", "ChatGPT", "Gemini", "Ollama", "this computer".
pub fn kind_named(heard: &str) -> Option<Kind> {
    let w = words(heard);
    if has(&w, &["openrouter", "open router", "open routers", "openrouters"]) {
        return Some(Kind::OpenRouter);
    }
    if has(&w, &["anthropic", "anthropics", "claude", "claudes", "anthropic key"]) {
        return Some(Kind::Anthropic);
    }
    if has(&w, &["openai", "open ai", "openais", "chatgpt", "chat gpt", "gpt"]) {
        return Some(Kind::OpenAI);
    }
    if has(&w, &["google", "googles", "gemini", "geminis"]) {
        return Some(Kind::Google);
    }
    if has(&w, &[
        "this computer", "my computer", "on the computer", "local", "locally", "local model", "ollama", "lm studio", "lmstudio", "llama cpp",
        "llama", "on device", "offline",
    ]) {
        return Some(Kind::Local);
    }
    None
}

/// An answer to setup's question or one of its steps.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Heard {
    Projord,
    /// Their own, not yet which.
    Own,
    Kind(Kind),
    /// "I've copied it", "done".
    Copied,
}

/// What `heard` answers, if anything.
pub fn heard(heard: &str) -> Option<Heard> {
    let w = words(heard);
    if let Some(k) = kind_named(heard) {
        return Some(Heard::Kind(k));
    }
    if has(&w, PROJORD) || has(&w, &["yours", "your ai", "the default", "default", "the first one", "first one", "the free one"]) {
        return Some(Heard::Projord);
    }
    if has(&w, &["my own", "mine", "own", "my key", "a key", "api key", "my api key", "the second one", "second one", "my ai"]) {
        return Some(Heard::Own);
    }
    if has(&w, &[
        "copied", "copy it", "got it", "done", "ready", "i have it", "ive got it", "pasted", "its copied", "all set", "here it is",
        "here you go", "i have the key", "got the key", "finished",
    ]) {
        return Some(Heard::Copied);
    }
    None
}

/// A change asked for by voice while awake.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Switch {
    Projord,
    /// Their own AI, the service if named.
    Own(Option<Kind>),
    /// Another model on this computer than the one paired.
    OtherLocal,
}

/// "Use my own AI", "use my OpenAI key", "use the model on this computer", "use Projord's AI",
/// "pair a different model": whole requests only, so "use Claude to write this" or "open Ollama"
/// stay tasks.
pub fn switch_request(text: &str) -> Option<Switch> {
    let w = words(text);
    let t = w.trim().trim_start_matches("pano ").trim_start_matches("hey pano ").trim_start_matches("please ").trim_end_matches(" please").trim();
    let t = t.trim_start_matches("can you ").trim_start_matches("could you ").trim_start_matches("i want to ").trim_start_matches("i d like to ");
    let lead = ["use ", "switch to ", "go back to ", "change to ", "connect ", "set up ", "pair "];
    let Some(rest) = lead.iter().find_map(|l| t.strip_prefix(l)) else { return None };
    let rest = rest.trim();
    let other = [
        "a different model", "another model", "a different local model", "another local model", "a different model on this computer",
        "another model on this computer", "a different model on my computer", "another model on my computer", "a new model",
    ];
    if other.contains(&rest) {
        return Some(Switch::OtherLocal);
    }
    let projord = ["projords ai", "projord ai", "projord", "projords model", "projord s ai"];
    if projord.contains(&rest) {
        return Some(Switch::Projord);
    }
    let own = ["my own ai", "my ai", "my own model", "my own key", "my key", "my api key", "my own api key", "an api key", "my own ai service"];
    if own.contains(&rest) {
        return Some(Switch::Own(None));
    }
    let local = [
        "the model on this computer", "a model on this computer", "my local model", "a local model", "the local model", "a model on my computer",
        "the model on my computer", "my model on this computer", "a model on my computer", "ollama", "lm studio", "my ollama model",
        "my lm studio model",
    ];
    if local.contains(&rest) {
        return Some(Switch::Own(Some(Kind::Local)));
    }
    for k in Kind::KEYS {
        let n = k.name().to_lowercase();
        let named = [format!("my {n} key"), format!("my own {n} key"), format!("my {n} api key"), format!("an {n} key"), format!("a {n} key")];
        if named.iter().any(|p| p == rest) {
            return Some(Switch::Own(Some(k)));
        }
    }
    None
}

/// "Never mind", "cancel": leaving the change.
pub fn is_cancel(heard: &str) -> bool {
    has(&words(heard), &["never mind", "nevermind", "cancel", "forget it", "leave it", "not now"])
}

// --- Lines Pano says --------------------------------------------------------------------------------

/// Expected answers, for the speech model.
pub const HEAR: &str = "Projord's AI. My own. Anthropic. OpenAI. Google Gemini. OpenRouter. A model on this computer. I've copied it. Done. Never mind.";

/// Setup's question, right after the account step.
pub const ASK: &str = "Would you like to use Projord's AI, or your own?";
pub const OWN: &str = "You can use a key from Anthropic, OpenAI, Google or OpenRouter, or a model on this computer. Which one?";
pub const UNCLEAR: &str = "Sorry, I didn't catch that. Would you like Projord's AI, or your own?";
pub const UNCLEAR_OWN: &str = "Sorry, I didn't catch which one. Anthropic, OpenAI, Google, OpenRouter, or a model on this computer?";
pub const PROJORD_CHOSEN: &str = "Okay, I'll use Projord's AI.";
pub const CANCELLED: &str = "Okay, I'll leave the AI as it is.";
pub const KEY_WAITING: &str = "Copy your key from the page I opened, and let me know when you have it.";
pub const NO_STORE: &str = "This computer has no safe place to keep a key, so I can't use one here.";
pub const NONE_FOUND: &str = "I couldn't find a model on this computer. You can use a key instead, or Projord's AI.";
pub const NO_OTHER: &str = "I couldn't find another model on this computer. You can use a key instead, or Projord's AI.";
pub const LOOKING: &str = "Looking for models on this computer";

/// Said once the service's page for making a key is open.
pub fn key_page_line(k: Kind) -> &'static str {
    match k {
        Kind::Anthropic => "I've opened Anthropic's page for making a key. Add credits under Billing first, since a Claude subscription doesn't include it. Copy the key, and let me know when you have it.",
        Kind::OpenAI => "I've opened OpenAI's page for making a key. Add a payment method under Billing first, since ChatGPT Plus doesn't include it. Copy the key, and let me know when you have it.",
        Kind::Google => "I've opened Google's page for making a key. There's a free tier to start with. Copy the key, and let me know when you have it.",
        Kind::OpenRouter | Kind::Local => "I've opened OpenRouter's page for making a key. Add credits for the best models. Copy the key, and let me know when you have it.",
    }
}

/// The service's page for making a key, as a link in the bar (its words are in [`no_browser_line`]).
pub fn key_page_link(k: Kind) -> crate::ui_state::Links {
    match k {
        Kind::Anthropic => &[("Anthropic's page", "https://platform.claude.com/settings/keys")],
        Kind::OpenAI => &[("OpenAI's page", "https://platform.openai.com/api-keys")],
        Kind::Google => &[("Google's page", "https://aistudio.google.com/apikey")],
        Kind::OpenRouter | Kind::Local => &[("OpenRouter's page", "https://openrouter.ai/settings/keys")],
    }
}

/// Said when no browser opened the page: it's a link in the bar instead.
pub fn no_browser_line(k: Kind) -> String {
    format!("I couldn't open a browser, so {}'s page for making a key is linked here. Copy the key, and let me know when you have it.", k.name())
}

pub fn not_a_key_line(k: Kind) -> String {
    format!("The clipboard doesn't hold a {} key. Copy the key from the page, then let me know.", k.name())
}

pub fn refused_line(k: Kind) -> String {
    format!("{} didn't accept that key. Copy it again, then let me know.", k.name())
}

pub fn unreachable_line(k: Kind) -> String {
    format!("I couldn't reach {} to check the key. Let me know when you're online, and I'll try again.", k.name())
}

/// Said when a request finds no key kept for the chosen service.
pub fn no_key_line(k: Kind) -> String {
    format!("I don't have your {} key on this computer anymore. I can set it up again whenever you like.", k.name())
}

/// Said once a choice is made.
pub fn chosen_line(c: &Choice) -> String {
    match c {
        Choice::Projord => PROJORD_CHOSEN.to_string(),
        Choice::Key(k) => format!("Connected to {}.", k.name()),
        Choice::Local(p) => format!("Connected to {}.", p.name),
    }
}

/// Said when the AI asked for is the one in use already.
pub fn already_line(c: &Choice) -> String {
    match c {
        Choice::Projord => "I'm already using Projord's AI.".to_string(),
        Choice::Key(k) => format!("I'm already using your {} key.", k.name()),
        Choice::Local(p) => format!("I'm already using {}.", p.name),
    }
}

/// How the settings name the AI in use (settings.rs).
pub fn service_line(cfg: &Config) -> Option<String> {
    if !cfg.own_ready() {
        return None;
    }
    Some(match cfg.own_ai? {
        Kind::Local => format!("{}, on this computer", cfg.local_ai.as_ref()?.name),
        k => format!("your own {} key", k.name()),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::local::Paired;

    fn cfg(json: &str) -> Config {
        serde_json::from_str(json).unwrap()
    }

    #[test]
    fn ready_only_with_a_key_kept_or_a_model_paired() {
        let c = cfg(r#"{"own_ai":"anthropic"}"#);
        assert!(!c.own_ready(), "no key kept");
        assert!(settings(&c).is_none());
        let c = cfg(r#"{"own_ai":"anthropic","stored_keys":["Anthropic"]}"#);
        assert!(c.own_ready() && c.connected());
        let s = settings(&c).unwrap();
        assert!(!s.projord, "never through Projord's relay");
        let own = s.own.unwrap();
        assert_eq!(own.base, "https://api.anthropic.com/v1");
        assert_eq!(account_value(&c), "anthropic");
        let c = cfg(r#"{"own_ai":"local"}"#);
        assert!(!c.own_ready());
        let mut c = cfg("{}");
        assert!(settings(&c).is_none(), "Projord's AI by default");
        assert_eq!(account_value(&c), "projord");
        let p = Paired { url: "http://localhost:11434/v1".into(), model: "gemma3:4b".into(), name: "gemma3 4b".into(), start: None, sees: Some(true) };
        assert!(apply(&mut c, &Choice::Local(p.clone())));
        assert!(c.own_ready() && c.ai_asked);
        let s = settings(&c).unwrap();
        assert_eq!(s.model, "gemma3:4b");
        assert_eq!(s.own.as_ref().unwrap().fast, None);
        assert!(!apply(&mut c, &Choice::Local(p)), "the same again changes nothing");
        assert!(apply(&mut c, &Choice::Projord));
        assert!(settings(&c).is_none() && c.local_ai.is_some(), "the pairing stays for later");
    }

    #[test]
    fn the_account_value_is_put_in_only_when_it_works_here() {
        let mut c = cfg(r#"{"stored_keys":["OpenAI"]}"#);
        assert!(!from_account(&mut c, "anthropic"), "no Anthropic key here");
        assert!(!from_account(&mut c, "local"), "nothing paired here");
        assert!(from_account(&mut c, "openai"));
        assert_eq!(c.own_ai, Some(Kind::OpenAI));
        assert!(from_account(&mut c, "projord"));
        assert_eq!(c.own_ai, None);
        assert!(!from_account(&mut c, "something"));
    }

    #[test]
    fn requests_leave_projords_hints_out() {
        let own = Own { kind: Kind::OpenAI, base: Kind::OpenAI.base().into(), model: "strong".into(), fast: Some("quick".into()) };
        let body = crate::llm::one_shot(crate::projord::OWN_MODEL, "sys", "hi");
        let b = prepare(&own, &body);
        assert!(b.get("projord").is_none());
        assert_eq!(b["model"], "quick", "outside a task: the quicker model");
        assert!(b.get("max_tokens").is_none() && b["max_completion_tokens"] == 1024);
        {
            let _task = crate::projord::task_scope();
            crate::projord::set_task(Some(true));
            assert_eq!(prepare(&own, &body)["model"], "strong");
        }
        let local = Own { kind: Kind::Local, base: "http://localhost:1234/v1".into(), model: "m".into(), fast: None };
        let b = prepare(&local, &body);
        assert_eq!(b["model"], "m");
        assert_eq!(b["max_tokens"], 1024);
    }

    #[test]
    fn keys_go_only_in_the_headers_of_their_own_service() {
        crate::vault::store::set_available(true);
        crate::vault::set("api-key-openrouter", "sk-or-test-0123456789abcdef").unwrap();
        let own = Own { kind: Kind::OpenRouter, base: Kind::OpenRouter.base().into(), model: "a/b".into(), fast: None };
        let (url, h) = endpoint(&own).unwrap();
        assert_eq!(url, "https://openrouter.ai/api/v1/chat/completions");
        assert!(h.iter().any(|(k, v)| k == "authorization" && v == "Bearer sk-or-test-0123456789abcdef"));
        assert!(!crate::gate::is_projord(&url));
        let gone = Own { kind: Kind::Google, base: Kind::Google.base().into(), model: "g".into(), fast: None };
        assert!(endpoint(&gone).unwrap_err().to_string().contains("Google key"));
    }

    #[test]
    fn keys_are_told_apart() {
        assert!(Kind::Anthropic.looks_like_key("sk-ant-api03-abcdefghijklmnopqrstuvwxyz"));
        assert!(!Kind::OpenAI.looks_like_key("sk-ant-api03-abcdefghijklmnopqrstuvwxyz"));
        assert!(Kind::OpenAI.looks_like_key("sk-proj-abcdefghijklmnopqrstuvwxyz"));
        assert!(Kind::Google.looks_like_key("AIzaSyAbcdefghijklmnopqrstuvwxyz"));
        assert!(Kind::OpenRouter.looks_like_key("sk-or-v1-abcdefghijklmnopqrstuvwxyz"));
        assert!(!Kind::OpenRouter.looks_like_key("sk-or-v1 abc defghijklmnopqrstuvwxyz"));
        for k in Kind::KEYS {
            assert_eq!(Kind::from_stored_name(k.stored_name()), Some(k));
            assert_eq!(Kind::from_id(k.id()), Some(k));
        }
    }

    #[test]
    fn hears_the_choice() {
        assert_eq!(heard("Projord's AI, please"), Some(Heard::Projord));
        assert_eq!(heard("My own."), Some(Heard::Own));
        assert_eq!(heard("I'll use my own key"), Some(Heard::Own));
        assert_eq!(heard("Claude"), Some(Heard::Kind(Kind::Anthropic)));
        assert_eq!(heard("Gemini"), Some(Heard::Kind(Kind::Google)));
        assert_eq!(heard("ChatGPT"), Some(Heard::Kind(Kind::OpenAI)));
        assert_eq!(heard("Open Router"), Some(Heard::Kind(Kind::OpenRouter)));
        assert_eq!(heard("the one on this computer"), Some(Heard::Kind(Kind::Local)));
        assert_eq!(heard("I use Ollama"), Some(Heard::Kind(Kind::Local)));
        assert_eq!(heard("Okay, I've copied it"), Some(Heard::Copied));
        assert_eq!(heard("What's the weather?"), None);
    }

    #[test]
    fn hears_a_change_asked_for() {
        assert_eq!(switch_request("Use my own AI."), Some(Switch::Own(None)));
        assert_eq!(switch_request("Pano, switch to Projord's AI"), Some(Switch::Projord));
        assert_eq!(switch_request("Use my OpenAI key"), Some(Switch::Own(Some(Kind::OpenAI))));
        assert_eq!(switch_request("use the model on this computer"), Some(Switch::Own(Some(Kind::Local))));
        assert_eq!(switch_request("Pair a different model."), Some(Switch::OtherLocal));
        assert_eq!(switch_request("Can you use another model on this computer?"), Some(Switch::OtherLocal));
        for task in ["Use Claude to write an email", "Open Ollama", "use my own words", "Use Chrome", "pair my headphones"] {
            assert_eq!(switch_request(task), None, "{task}");
        }
    }

    #[test]
    fn lines_sound_spoken() {
        for k in Kind::KEYS {
            for line in [key_page_line(k).to_string(), not_a_key_line(k), refused_line(k), unreachable_line(k), no_key_line(k)] {
                assert!(!line.contains('"') && !line.contains('\u{2014}') && !line.to_lowercase().contains("say "), "{line}");
            }
        }
    }
}

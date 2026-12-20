//! Connecting an AI service by voice (plan part M, step 2), right after the terms.
//!
//! Pano lists the choices and you say one. For your own key, Pano opens the service's page for
//! making one in your browser; you copy it and say "I've copied my key", and Pano reads it from
//! the clipboard once, checks it with the service, and keeps it. For a model on this computer,
//! Pano finds the program running it, or opens Ollama's download page. Nothing is typed or
//! clicked in Panoram.

use crate::config::Provider;
use anyhow::{bail, Result};
use std::sync::Mutex;
use std::time::Duration;

/// What was said, as a choice.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Choice {
    Service(Provider),
    /// "My own key", without saying whose.
    OwnKey,
    /// "On this computer".
    Local,
}

/// The question, with the choices as bullet points.
pub const ASK: &str = "Which AI should I use? Say one:\n\
    \u{2022} A free model on this computer, with Ollama, LM Studio or llama.cpp\n\
    \u{2022} Your own key from Anthropic, OpenAI, Google Gemini or OpenRouter";

/// After "my own key" without a service.
pub const WHICH_SERVICE: &str = "Whose key? Say Anthropic, OpenAI, Google Gemini or OpenRouter.";

/// What the speech model is told to expect while choosing an AI (whisper::hint).
pub const HEAR: &str = "This computer. My own key. OpenAI. Anthropic. Claude. Google Gemini. OpenRouter. I've copied my key. Done. Never mind. Actually, I want a different one.";

pub const UNCLEAR: &str = "I didn't catch which one. Say \u{201c}this computer\u{201d}, or the service for your key: Anthropic, OpenAI, Google Gemini or OpenRouter.";

fn words(heard: &str) -> String {
    let lower = heard.to_lowercase();
    let w: Vec<&str> = lower.split(|c: char| !c.is_alphanumeric()).filter(|w| !w.is_empty()).collect();
    format!(" {} ", w.join(" "))
}

/// The choice in what was said, if any.
pub fn choice(heard: &str) -> Option<Choice> {
    let w = words(heard);
    let has = |list: &[&str]| list.iter().any(|p| w.contains(&format!(" {p} ")));
    let service = if has(&["openrouter", "open router"]) {
        Some(Provider::OpenRouter)
    } else if has(&["anthropic", "claude", "clod", "cloud key"]) {
        Some(Provider::Anthropic)
    } else if has(&["openai", "open ai", "chatgpt", "chat gpt", "gpt"]) {
        Some(Provider::OpenAI)
    } else if has(&["gemini", "google"]) {
        Some(Provider::Gemini)
    } else {
        None
    };
    if let Some(p) = service {
        return Some(Choice::Service(p));
    }
    if has(&["this computer", "my computer", "local", "locally", "ollama", "olama", "lm studio", "llama", "free", "offline", "first one", "the first"]) {
        return Some(Choice::Local);
    }
    if has(&["my own key", "own key", "a key", "my key", "api key", "second one", "the second", "my own"]) {
        return Some(Choice::OwnKey);
    }
    None
}

/// What the set phrases below find in what was said, as a label from
/// training/understand/SPEC.md.
pub fn rules_label(heard: &str) -> Option<&'static str> {
    match choice(heard) {
        Some(Choice::Service(p)) => Some(match p {
            Provider::Anthropic => "anthropic",
            Provider::OpenAI => "openai",
            Provider::Gemini => "gemini",
            _ => "openrouter",
        }),
        Some(Choice::Local) => Some("local"),
        Some(Choice::OwnKey) => Some("own_key"),
        None if wants_other(heard) => Some("other"),
        None if is_cancel(heard) => Some("cancel"),
        None if says_copied(heard) => Some("copied"),
        None if says_done(heard) => Some("done"),
        None => None,
    }
}

/// What was meant, with the small model on this computer (understand.rs) behind the phrases.
pub fn meant(heard: &str) -> Option<&'static str> {
    crate::understand::meant(crate::understand::Step::Connect, heard, rules_label(heard))
}

/// "What's an API key?", "is it free?".
pub const ABOUT_KEYS: &str = "A key is like a password that lets me use an AI service on your account. You make one on the service's website, and you pay them for what I use, usually a few cents at a time. Google Gemini has a free tier to start with. Your key is kept on this computer and only sent to that service.";

/// "What's Ollama?", "is the free one any good?".
pub const ABOUT_LOCAL: &str = "The free option runs a model right on your computer, with a program like Ollama, so nothing you say or show leaves it. It's slower and makes more mistakes than the online services, and it works best on a strong computer with a graphics card.";

/// "Actually, a different one" / "go back" / "change it": back to the choices, without naming one.
pub fn wants_other(heard: &str) -> bool {
    let w = words(heard);
    let has = |list: &[&str]| list.iter().any(|p| w.contains(&format!(" {p} ")));
    has(&[
        "different one", "another one", "other one", "a different", "something else", "go back", "change it", "change my mind",
        "changed my mind", "switch", "not that one", "wrong one", "start over", "other options", "the options", "what are my options",
        "what were the options", "which ones", "choose again", "pick again",
    ])
}

pub const OTHER: &str = "Sure. Which one would you like instead? Say one:\n\
    \u{2022} A free model on this computer, with Ollama, LM Studio or llama.cpp\n\
    \u{2022} Your own key from Anthropic, OpenAI, Google Gemini or OpenRouter";

pub const NO_LOCAL: &str = "I don't see a program running a model on this computer. I've opened Ollama's download page: install it, load a model that can see images, like open-model 9B, then say \u{201c}done\u{201d}.";

/// Said to anything else while waiting for a copied key: no AI is connected yet to answer it.
pub fn waiting_key_line(p: Provider) -> String {
    format!(
        "I can answer once an AI is connected. Copy your {} key from the page I opened, then say \u{201c}I've copied my key\u{201d}.",
        name(p)
    )
}

/// Said to anything else while waiting for a model program on this computer.
pub const WAITING_LOCAL: &str = "I can answer once an AI is connected. When a model is loaded in Ollama, LM Studio or llama.cpp, say \u{201c}done\u{201d}.";

pub const CANCELLED: &str = "Okay, I'll leave the AI service as it is.";

/// "Never mind", "cancel", "stop": leaving connecting a service from settings.
pub fn is_cancel(heard: &str) -> bool {
    let w = words(heard);
    ["never mind", "nevermind", "cancel", "stop", "forget it", "not now", "leave it", "skip"]
        .iter()
        .any(|p| w.contains(&format!(" {p} ")))
}

/// "I've copied my key", "done", "got it".
pub fn says_copied(heard: &str) -> bool {
    let w = words(heard);
    ["copied", "copy it", "got it", "done", "ready", "i have it", "i've got it", "pasted", "it's copied"]
        .iter()
        .any(|p| w.contains(&format!(" {p} ")))
}

/// "Done" after installing a model program.
pub fn says_done(heard: &str) -> bool {
    let w = words(heard);
    ["done", "ready", "installed", "it's running", "try again", "check again", "okay", "ok"].iter().any(|p| w.contains(&format!(" {p} ")))
}

/// Said after opening a service's key page.
pub fn key_page_line(p: Provider) -> String {
    let tip = match p {
        Provider::Anthropic => "Add credits under Billing first: a Claude subscription doesn't include it.",
        Provider::OpenAI => "Add a payment method under Billing first: ChatGPT Plus doesn't include it.",
        Provider::Gemini => "There's a free tier to start with.",
        Provider::OpenRouter => "Add credits for the best models.",
        Provider::Local => "",
    };
    format!(
        "I've opened {}'s page for making a key in your browser. {tip} Copy the key, then say \u{201c}I've copied my key\u{201d}.",
        name(p)
    )
}

/// The service's name as said aloud.
pub fn name(p: Provider) -> &'static str {
    match p {
        Provider::Anthropic => "Anthropic",
        Provider::OpenAI => "OpenAI",
        Provider::Gemini => "Google",
        Provider::OpenRouter => "OpenRouter",
        Provider::Local => "this computer",
    }
}

/// Whether text looks like a key for this service (before asking the service).
pub fn looks_like_key(p: Provider, key: &str) -> bool {
    let k = key.trim();
    if k.len() < 20 || k.len() > 300 || k.chars().any(char::is_whitespace) {
        return false;
    }
    match p {
        Provider::Anthropic => k.starts_with("sk-ant-"),
        Provider::OpenRouter => k.starts_with("sk-or-"),
        Provider::OpenAI => k.starts_with("sk-") && !k.starts_with("sk-ant-") && !k.starts_with("sk-or-"),
        Provider::Gemini => k.starts_with("AIza"),
        Provider::Local => false,
    }
}

/// Opens a page in the browser (a service's key page, or where to get a model program).
pub fn open_page(url: &str) {
    let opener = if cfg!(windows) { "explorer" } else if cfg!(target_os = "macos") { "open" } else { "xdg-open" };
    let _ = std::process::Command::new(opener).arg(url).spawn();
}

/// The text on the clipboard, once. Not logged anywhere.
pub fn clipboard_text() -> Option<String> {
    arboard::Clipboard::new().ok()?.get_text().ok().map(|t| t.trim().to_string())
}

/// Asks the service whether the key works (by listing its models; OpenRouter: its key page).
pub fn check_key(p: Provider, key: &str) -> Result<()> {
    crate::agreement::require()?;
    if p == Provider::OpenRouter {
        let agent: ureq::Agent = ureq::Agent::config_builder()
            .timeout_global(Some(Duration::from_secs(20)))
            .http_status_as_error(false)
            .build()
            .into();
        let res = agent
            .get(&format!("{}/key", crate::config::OPENROUTER_URL))
            .header("Authorization", &format!("Bearer {}", key.trim()))
            .call()?;
        if !res.status().is_success() {
            bail!("OpenRouter didn't accept the key ({})", res.status());
        }
        return Ok(());
    }
    crate::models::check(p, key.trim())
}

/// A connection made by voice, for the window to keep in config.json.
#[derive(Clone, Debug, PartialEq)]
pub enum Connection {
    Key(Provider, String),
    Local(String),
}

static DELIVERED: Mutex<Option<Connection>> = Mutex::new(None);

pub fn deliver(c: Connection) {
    if let Ok(mut d) = DELIVERED.lock() {
        *d = Some(c);
    }
}

pub fn take_delivered() -> Option<Connection> {
    DELIVERED.lock().ok().and_then(|mut d| d.take())
}

/// Keeps a connection in the settings.
pub fn apply(cfg: &mut crate::config::Config, c: &Connection) {
    match c {
        Connection::Key(p, key) => {
            cfg.keys.insert(*p, key.trim().to_string());
            cfg.provider = *p;
        }
        Connection::Local(url) => {
            cfg.local_url = url.clone();
            cfg.provider = Provider::Local;
        }
    }
    cfg.chose_start = true;
}

/// Said (green) once connected.
pub fn connected_line(c: &Connection) -> String {
    match c {
        Connection::Key(p, _) => format!("Connected to {}.", crate::config::Provider::label(*p)),
        Connection::Local(_) => "Connected to the model on this computer.".to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn understands_the_choices() {
        assert_eq!(choice("Gemini."), Some(Choice::Service(Provider::Gemini)));
        assert_eq!(choice("My own Gemini key"), Some(Choice::Service(Provider::Gemini)));
        assert_eq!(choice("Let's use Claude."), Some(Choice::Service(Provider::Anthropic)));
        assert_eq!(choice("OpenAI please"), Some(Choice::Service(Provider::OpenAI)));
        assert_eq!(choice("Open router."), Some(Choice::Service(Provider::OpenRouter)));
        assert_eq!(choice("The one on this computer."), Some(Choice::Local));
        assert_eq!(choice("Ollama"), Some(Choice::Local));
        assert_eq!(choice("My own key."), Some(Choice::OwnKey));
        assert_eq!(choice("What's the weather?"), None);
    }

    #[test]
    fn hears_when_the_key_is_copied() {
        assert!(says_copied("I've copied my key."));
        assert!(says_copied("Okay, got it."));
        assert!(!says_copied("Wait a second."));
    }

    #[test]
    fn checks_the_key_shape() {
        assert!(looks_like_key(Provider::Gemini, "AIzaSyA1234567890abcdefghijklmnop"));
        assert!(!looks_like_key(Provider::Gemini, "sk-ant-api03-1234567890abcdefghij"));
        assert!(looks_like_key(Provider::Anthropic, "sk-ant-api03-1234567890abcdefghij"));
        assert!(!looks_like_key(Provider::OpenAI, "sk-ant-api03-1234567890abcdefghij"));
        assert!(looks_like_key(Provider::OpenAI, "sk-proj-1234567890abcdefghijkl"));
        assert!(!looks_like_key(Provider::OpenAI, "hello there, this is not a key"));
    }
}

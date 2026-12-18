//! Persistent settings: chosen provider, one API key per provider, optional model overrides.

use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::path::PathBuf;

#[derive(Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Debug, Default)]
pub enum Provider {
    #[default]
    Anthropic,
    OpenAI,
    Gemini,
}

impl Provider {
    pub const ALL: [Provider; 3] = [Provider::Anthropic, Provider::OpenAI, Provider::Gemini];

    pub fn label(self) -> &'static str {
        match self {
            Provider::Anthropic => "Anthropic (Claude)",
            Provider::OpenAI => "OpenAI",
            Provider::Gemini => "Google Gemini",
        }
    }

    /// The page where the user creates an API key for this service.
    pub fn key_url(self) -> &'static str {
        match self {
            Provider::Anthropic => "https://platform.claude.com/settings/keys",
            Provider::OpenAI => "https://platform.openai.com/api-keys",
            Provider::Gemini => "https://aistudio.google.com/apikey",
        }
    }

    /// Short steps for getting a key, shown when hovering the "Get a key" link.
    pub fn key_steps(self) -> &'static str {
        match self {
            Provider::Anthropic => "1. Sign in to the Claude Console (or create an account).\n2. Click \"Create Key\", name it Panoram, and copy it.\n3. Paste it here. Add credits under Billing first: usage is pay-as-you-go.\n\nA Claude Pro or Max subscription doesn't include API access.",
            Provider::OpenAI => "1. Sign in to the OpenAI Platform (or create an account).\n2. Click \"Create new secret key\", name it Panoram, and copy it.\n3. Paste it here. Add a payment method under Billing first.\n\nA ChatGPT Plus subscription doesn't include API access.",
            Provider::Gemini => "1. Sign in to Google AI Studio with your Google account.\n2. Click \"Create API key\" and copy it.\n3. Paste it here. There's a free tier with lower limits.",
        }
    }

    /// Tier 3, strong: the vision-action model that sees the screen and drives the mouse and
    /// keyboard. Auto gives it commands that take several steps or judgement, and anything the
    /// fast model gets stuck on.
    pub fn default_agent_model(self) -> &'static str {
        match self {
            Provider::Anthropic => "claude-opus-5-5",
            Provider::OpenAI => "gpt-6.3-astra",
            Provider::Gemini => "gemini-4-carbon",
        }
    }

    /// Tier 3, fast: what Auto uses for quick commands ("open Chrome", "scroll down", "click
    /// Reply"). Each is the service's quicker model that still sees the screen and calls tools
    /// reliably: OpenAI describes GPT-6.1 Terra as "fast, efficient ... precise computer use", and
    /// Google recommends Gemini 3.8 Flash for computer use.
    pub fn fast_agent_model(self) -> &'static str {
        match self {
            Provider::Anthropic => "claude-sonnet-5-5",
            Provider::OpenAI => "gpt-6.1-terra",
            Provider::Gemini => "gemini-3.8-flash",
        }
    }

    /// Tier 2: a small, cheap, text-only model that routes transcribed speech.
    pub fn default_router_model(self) -> &'static str {
        match self {
            Provider::Anthropic => "claude-haiku-5-5",
            Provider::OpenAI => "gpt-6-luna",
            Provider::Gemini => "gemini-3.5-flash-lite",
        }
    }
}

#[derive(Clone, Serialize, Deserialize, Default)]
pub struct Config {
    #[serde(default)]
    pub provider: Provider,
    #[serde(default)]
    pub keys: HashMap<Provider, String>,
    #[serde(default)]
    pub agent_models: HashMap<Provider, String>,
    #[serde(default)]
    pub router_models: HashMap<Provider, String>,
    /// Speak replies aloud (off by default: replies show as captions). Also toggled by voice.
    #[serde(default)]
    pub speak_replies: bool,
    /// Off switch for taking over (on by default): pressing a key or clicking stops the task.
    #[serde(default)]
    pub no_takeover: bool,
    /// Opt-in: send what was said and how commands turned out, to help improve Panoram.
    #[serde(default)]
    pub share_usage: bool,
    /// A random id for this installation, so usage data from one install can be grouped. Not
    /// tied to the user's identity. Created the first time usage sharing is turned on.
    #[serde(default)]
    pub install_id: String,
    /// The [`TERMS_VERSION`] the user accepted; 0 = not yet.
    #[serde(default)]
    pub accepted_terms: u32,
    /// Whether the one-time "share usage data?" question was answered (either way).
    #[serde(default)]
    pub usage_asked: bool,
    /// For a developer's own copy only, set by hand in config.json (no setting in the window):
    /// upload this copy's logs as they're written (see logs.rs).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub dev_upload_logs: bool,
}

/// Bump when the Terms of Use or Privacy Policy on projord.com change materially: every copy then
/// asks to accept again before it can be enabled.
pub const TERMS_VERSION: u32 = 2;
pub const TERMS_URL: &str = "https://www.projord.com/panoram/terms";
pub const PRIVACY_URL: &str = "https://www.projord.com/privacy";

impl Config {
    pub fn terms_accepted(&self) -> bool {
        self.accepted_terms >= TERMS_VERSION
    }
}

/// Everything a running session needs, resolved from [`Config`].
#[derive(Clone)]
pub struct RunSettings {
    pub provider: Provider,
    pub api_key: String,
    /// The strong action model, or the one the user picked.
    pub agent_model: String,
    /// Auto: the fast action model for quick commands (`agent_model` takes the rest). None when
    /// the user picked an action model.
    pub fast_model: Option<String>,
    pub router_model: String,
}

impl Config {
    pub fn load() -> Config {
        std::fs::read_to_string(config_path())
            .ok()
            .and_then(|s| serde_json::from_str(&s).ok())
            .unwrap_or_default()
    }

    pub fn save(&self) {
        let path = config_path();
        if let Some(dir) = path.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        if let Ok(s) = serde_json::to_string_pretty(self) {
            let _ = std::fs::write(path, s);
        }
    }

    pub fn run_settings(&self) -> RunSettings {
        let p = self.provider;
        let pick = |m: &HashMap<Provider, String>, d: &str| {
            m.get(&p)
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| d.to_string())
        };
        RunSettings {
            provider: p,
            api_key: self.keys.get(&p).cloned().unwrap_or_default().trim().to_string(),
            agent_model: pick(&self.agent_models, p.default_agent_model()),
            fast_model: self
                .agent_models
                .get(&p)
                .is_none_or(|m| m.trim().is_empty())
                .then(|| p.fast_agent_model().to_string()),
            router_model: pick(&self.router_models, p.default_router_model()),
        }
    }
}

pub fn app_dir() -> PathBuf {
    dirs::data_local_dir()
        .unwrap_or_else(|| PathBuf::from("."))
        .join("Panoram")
}

pub fn config_path() -> PathBuf {
    app_dir().join("config.json")
}

pub fn models_dir() -> PathBuf {
    app_dir().join("models")
}

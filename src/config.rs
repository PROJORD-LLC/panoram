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

    /// Tier 3: the vision-action model that sees the screen and drives the mouse/keyboard.
    pub fn default_agent_model(self) -> &'static str {
        match self {
            Provider::Anthropic => "claude-opus-5-5",
            Provider::OpenAI => "gpt-6.3-astra",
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
}

/// Everything a running session needs, resolved from [`Config`].
#[derive(Clone)]
pub struct RunSettings {
    pub provider: Provider,
    pub api_key: String,
    pub agent_model: String,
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

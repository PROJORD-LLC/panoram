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
    /// OpenRouter: one key for models from many companies, through its OpenAI-compatible API.
    OpenRouter,
    /// A model running on this computer behind an OpenAI-compatible server (Ollama, LM Studio,
    /// llama.cpp). No key, no charges; nothing leaves the computer.
    Local,
    /// Projord's own model, hosted by Projord and reached only through Projord's relay
    /// (projord.rs), in the OpenAI Chat Completions format. Never picked in the settings (not in
    /// [`Provider::ALL`]); on unless `Config::projord_model_off` is set.
    Projord,
}

/// OpenRouter's OpenAI-compatible API.
pub const OPENROUTER_URL: &str = "https://openrouter.ai/api/v1";

impl Provider {
    pub const ALL: [Provider; 5] =
        [Provider::Anthropic, Provider::OpenAI, Provider::Gemini, Provider::OpenRouter, Provider::Local];

    pub fn label(self) -> &'static str {
        match self {
            Provider::Anthropic => "Anthropic (Claude)",
            Provider::OpenAI => "OpenAI",
            Provider::Gemini => "Google Gemini",
            Provider::OpenRouter => "OpenRouter",
            Provider::Local => "On this computer (free)",
            Provider::Projord => "Projord's own model",
        }
    }

    /// Speaks the OpenAI Chat Completions format at an address (OpenRouter, local servers).
    pub fn is_compatible(self) -> bool {
        matches!(self, Provider::OpenRouter | Provider::Local | Provider::Projord)
    }

    /// Whether this service needs an API key. A local server doesn't, and Projord's own model
    /// uses the Projord sign-in.
    pub fn needs_key(self) -> bool {
        !matches!(self, Provider::Local | Provider::Projord)
    }

    /// The page where the user creates an API key for this service (for Local: where to get a
    /// program that runs models).
    pub fn key_url(self) -> &'static str {
        match self {
            Provider::Anthropic => "https://platform.claude.com/settings/keys",
            Provider::OpenAI => "https://platform.openai.com/api-keys",
            Provider::Gemini => "https://aistudio.google.com/apikey",
            Provider::OpenRouter => "https://openrouter.ai/settings/keys",
            Provider::Local => "https://ollama.com/download",
            Provider::Projord => "",
        }
    }

    /// Short steps for getting a key, shown when hovering the "Get a key" link.
    pub fn key_steps(self) -> &'static str {
        match self {
            Provider::Anthropic => "1. Sign in to the Claude Console (or create an account).\n2. Click \"Create Key\", name it Panoram, and copy it.\n3. Paste it here. Add credits under Billing first: usage is pay-as-you-go.\n\nA Claude Pro or Max subscription doesn't include API access.",
            Provider::OpenAI => "1. Sign in to the OpenAI Platform (or create an account).\n2. Click \"Create new secret key\", name it Panoram, and copy it.\n3. Paste it here. Add a payment method under Billing first.\n\nA ChatGPT Plus subscription doesn't include API access.",
            Provider::Gemini => "1. Sign in to Google AI Studio with your Google account.\n2. Click \"Create API key\" and copy it.\n3. Paste it here. There's a free tier with lower limits.",
            Provider::OpenRouter => "1. Sign in to OpenRouter (or create an account).\n2. Click \"Create API Key\", name it Panoram, and copy it.\n3. Paste it here. Add credits for the best models; a few free models work without any, with a daily limit.",
            Provider::Projord => "",
            Provider::Local => "Runs a model on this computer: free, and nothing leaves it.\n1. Install Ollama, LM Studio or llama.cpp.\n2. Load a model that can see images and use tools, such as open-model 9B.\n3. Panoram finds it by itself, or paste its address here.\n\nNeeds a graphics card with about 8 GB; slower and less accurate than the online services.",
        }
    }

    /// The address of a service that speaks the OpenAI format; empty for the others. Local's
    /// address is the user's, from [`Config::local_url`].
    pub fn fixed_url(self) -> &'static str {
        match self {
            Provider::OpenRouter => OPENROUTER_URL,
            _ => "",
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
            Provider::OpenRouter => "anthropic/claude-opus-5.5",
            // Whatever model the local server has loaded (picked when Panoram starts).
            Provider::Local => "",
            Provider::Projord => crate::projord::OWN_MODEL,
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
            Provider::OpenRouter => "anthropic/claude-sonnet-5.5",
            Provider::Local => "",
            Provider::Projord => crate::projord::OWN_MODEL,
        }
    }

    /// Tier 2: a small, cheap, text-only model that routes transcribed speech.
    pub fn default_router_model(self) -> &'static str {
        match self {
            Provider::Anthropic => "claude-haiku-5-5",
            Provider::OpenAI => "gpt-6-luna",
            Provider::Gemini => "gemini-3.5-flash-lite",
            Provider::OpenRouter => "anthropic/claude-haiku-5.5",
            Provider::Local => "",
            Provider::Projord => crate::projord::OWN_MODEL,
        }
    }
}

#[derive(Clone, Serialize, Deserialize, Default)]
pub struct Config {
    #[serde(default)]
    pub provider: Provider,
    /// The person's own AI keys, in memory. On disk they're in the credential store (keys.rs);
    /// config.json has them only where there's no store.
    #[serde(default, skip_serializing_if = "HashMap::is_empty")]
    pub keys: HashMap<Provider, String>,
    /// Which services' keys are in the credential store (keys.rs).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub stored_keys: Vec<Provider>,
    #[serde(default)]
    pub agent_models: HashMap<Provider, String>,
    #[serde(default)]
    pub router_models: HashMap<Provider, String>,
    /// The local server's OpenAI-compatible address, e.g. http://localhost:11434/v1. Filled in
    /// when Panoram finds one running; empty until then.
    #[serde(default)]
    pub local_url: String,
    /// Panoram runs the model on this computer itself: it starts it when it opens and stops it
    /// when it quits. Its own free model (free_model.rs), or what [`Config::local_start`] names.
    #[serde(default)]
    pub free_model: bool,
    /// What Panoram starts for the model on this computer when it isn't the free model: a model
    /// file it found, run by its own llama-server, or Ollama or LM Studio it found installed
    /// (local.rs). None: the free model, or a server someone else runs.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub local_start: Option<LocalStart>,
    /// Speak replies aloud in Pano's own voice (on by default; captions always show the words
    /// too). Also turned on and off by voice. Stored under a new name: the old setting was off
    /// by default for Windows' voice, and Pano's own voice starts on for everyone.
    #[serde(rename = "voice_replies", default = "yes")]
    pub speak_replies: bool,
    /// The language Pano speaks and hears (lang/mod.rs code: "en", "es", "pt-BR"…). English
    /// until another is picked by voice.
    #[serde(default = "default_language")]
    pub language: String,
    /// Which of Pano's voices it speaks in (voices.rs).
    #[serde(default = "default_voice")]
    pub voice: String,
    /// Off switch for taking over (on by default): pressing a key or clicking stops the task.
    #[serde(default)]
    pub no_takeover: bool,
    /// Widgets' sounds (the games' clacks and card snaps) are muted, all widgets at once: "mute
    /// the game". On by default.
    #[serde(default)]
    pub widget_sounds_off: bool,
    /// Opt-in: send what was said and how commands turned out, to help improve Panoram.
    #[serde(default)]
    pub share_usage: bool,
    /// A random id for this installation, so usage data from one install can be grouped. Not
    /// tied to the user's identity. Created the first time usage sharing is turned on.
    #[serde(default)]
    pub install_id: String,
    /// The [`TERMS_VERSION`] the user accepted; 0 = not yet. From version 4, set only from a
    /// receipt Projord signed (agreement.rs).
    #[serde(default)]
    pub accepted_terms: u32,
    /// Projord's signed receipt for agreeing to the terms by voice (agreement.rs), as JSON.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub terms_receipt: String,
    /// The install id the receipt was made for. "Delete my data" gives the install a new id; the
    /// agreement (kept, by law) stays with the one it was given under.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub agreed_install_id: String,
    /// Whether the one-time "share usage data?" question was answered (either way).
    #[serde(default)]
    pub usage_asked: bool,
    /// Pano has said that usage data is now part of the Training Program (usage_notice.rs), to
    /// someone who had `share_usage` on.
    #[serde(default)]
    pub usage_merge_told: bool,
    /// The user turned off starting Panoram with the computer (part K); on by default.
    #[serde(default)]
    pub autostart_off: bool,
    /// Pano has said that Panoram starts with the computer (sleep.rs `start_notice`); it's set to
    /// start with the computer only after that.
    #[serde(default)]
    pub start_told: bool,
    /// Panoram's first-start intro has played (chime.rs); every later start has the start chime.
    #[serde(default)]
    pub intro_played: bool,
    /// Picked a way to start on the first screen (on this computer, or an API key): until then,
    /// and while nothing is connected, the first screen shows instead of the AI service settings.
    #[serde(default)]
    pub chose_start: bool,
    /// For a developer's own copy only, set by hand in config.json (no setting in the window):
    /// upload this copy's logs as they're written (see logs.rs).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub dev_upload_logs: bool,
    /// Takes Projord's own model out of Projord's AI models (projord.rs `OWN_MODEL`). It's one of
    /// them from launch, picked by the router like the rest (owner, Dec 21, 2026); this is only a
    /// way to switch it off by hand in config.json, with no setting in the window.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub projord_model_off: bool,
}

/// What Panoram starts for a model on this computer it found (local.rs), kept so it starts again
/// each time Panoram opens.
#[derive(Clone, Serialize, Deserialize, Debug, PartialEq)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum LocalStart {
    /// A model file, run by Panoram's own llama-server, with its image part if it has one.
    File {
        model: PathBuf,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        mmproj: Option<PathBuf>,
    },
    /// Ollama, started with `ollama serve`.
    Ollama { program: PathBuf },
    /// LM Studio's server, started with `lms server start`.
    LmStudio { lms: PathBuf },
}

/// The address of one of Panoram's legal pages on projord.com: `legal_page!("terms")` is the plain
/// address, which shows the latest released version; `legal_page!("terms", 4)` is version 4's own
/// page, kept there for good (projord repo, js/data/legal-versions.js). Every copy links to the
/// version it asks people to agree to. The one place these addresses are made;
/// scripts/check-legal-pages.mjs reads the versions below to check the pages are live.
macro_rules! legal_page {
    ($page:literal) => {
        concat!("https://www.projord.com/panoram/", $page)
    };
    ($page:literal, $($version:tt)+) => {
        concat!("https://www.projord.com/panoram/", $page, "/v", $($version)+)
    };
}
pub(crate) use legal_page;

/// [`TERMS_VERSION`] as a literal, so the page addresses can carry it.
macro_rules! terms_version {
    () => {
        4
    };
}

/// Bump when the Terms of Use or Privacy Policy on projord.com change materially: every copy then
/// asks to accept again before it can be enabled. Raise it in `terms_version!` above.
pub const TERMS_VERSION: u32 = terms_version!();
pub const TERMS_URL: &str = legal_page!("terms", terms_version!());
pub const PRIVACY_URL: &str = legal_page!("privacy", terms_version!());

/// The last terms version accepted by clicking a button. Later versions are agreed to by voice,
/// with Projord's receipt (agreement.rs).
pub const LAST_CLICKED_TERMS: u32 = 3;

impl Config {
    /// Agreed to the current terms, so Panoram may be used: confirmed by Projord, or agreed on
    /// this computer and waiting to be sent (agreement.rs). Cheap (called every frame).
    pub fn terms_accepted(&self) -> bool {
        self.terms_confirmed() || crate::agreement::agreed_here()
    }

    /// Projord confirmed the agreement to the current terms. The receipt's signature is checked
    /// at start by [`crate::agreement::check_at_start`], which resets this if it doesn't hold.
    pub fn terms_confirmed(&self) -> bool {
        self.accepted_terms >= TERMS_VERSION && (TERMS_VERSION <= LAST_CLICKED_TERMS || !self.terms_receipt.is_empty())
    }
}

/// Everything a running session needs, resolved from [`Config`].
#[derive(Clone)]
pub struct RunSettings {
    pub provider: Provider,
    pub api_key: String,
    /// For services that speak the OpenAI format: the API's address, without a trailing slash
    /// (`.../v1`). Empty for the others.
    pub base_url: String,
    /// The strong action model, or the one the user picked.
    pub agent_model: String,
    /// Auto: the fast action model for quick commands (`agent_model` takes the rest). None when
    /// the user picked an action model.
    pub fast_model: Option<String>,
    pub router_model: String,
    /// Projord's AI: `provider` through Projord's relay (projord.rs), with the Projord sign-in in
    /// place of a key, counted against the account's usage.
    pub projord: bool,
    /// Projord's AI only: the model on this computer, for simple requests (understanding what was
    /// said), when one is installed. Never counted; a failure steps up to the relay.
    pub simple_local: Option<Box<RunSettings>>,
}

impl Config {
    pub fn load() -> Config {
        let mut cfg: Config = std::fs::read_to_string(config_path())
            .ok()
            .and_then(|s| serde_json::from_str(&s).ok())
            // A first start gets the same defaults as a settings file missing a setting.
            .unwrap_or_else(|| serde_json::from_str("{}").unwrap_or_default());
        if !cfg!(test) {
            keep_folder_private();
        }
        // AI keys come from the credential store; any still in the file move there.
        if crate::keys::after_load(&mut cfg) && !cfg!(test) {
            cfg.write();
        }
        cfg
    }

    pub fn save(&self) {
        self.write();
        // Settings by voice reads them from here.
        crate::settings::publish(self);
    }

    /// Writes config.json, with AI keys in the credential store instead (keys.rs). Tests never
    /// touch the real store, so they write the file as it was.
    fn write(&self) {
        let path = config_path();
        if let Some(dir) = path.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        let on_disk = if cfg!(test) { self.clone() } else { crate::keys::for_file(self) };
        if let Ok(s) = serde_json::to_string_pretty(&on_disk) {
            let _ = std::fs::write(path, s);
        }
    }

    pub fn run_settings(&self) -> RunSettings {
        if self.uses_projord() {
            // Projord's AI picks the model for each request by level (projord.rs `chain`). These
            // name one model at one company, the everyday level's first, so anything that uses
            // them directly sends a request the relay understands. The model on this computer
            // for simple requests is added when the engine starts, if one is installed
            // (`simple_local`).
            use crate::projord::{route, settings_for, Level};
            return settings_for(route(Level::Everyday));
        }
        let p = self.provider;
        let pick = |m: &HashMap<Provider, String>, d: &str| {
            m.get(&p)
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| d.to_string())
        };
        let agent_model = pick(&self.agent_models, p.default_agent_model());
        RunSettings {
            provider: p,
            api_key: self.keys.get(&p).cloned().unwrap_or_default().trim().to_string(),
            base_url: self.base_url(),
            // A local server runs one model at a time: Auto has no fast model to switch to.
            fast_model: (p != Provider::Local
                && self.agent_models.get(&p).is_none_or(|m| m.trim().is_empty()))
            .then(|| p.fast_agent_model().to_string()),
            // Locally, the router uses the action model unless another is picked, so only one
            // model has to be loaded.
            router_model: match self.router_models.get(&p).map(|s| s.trim()).filter(|s| !s.is_empty()) {
                Some(m) => m.to_string(),
                None if p == Provider::Local => agent_model.clone(),
                None => p.default_router_model().to_string(),
            },
            agent_model,
            projord: false,
            simple_local: None,
        }
    }

    /// The chosen service's OpenAI-compatible address, if it has one.
    pub fn base_url(&self) -> String {
        match self.provider {
            Provider::Local => self.local_url.trim().trim_end_matches('/').to_string(),
            p => p.fixed_url().to_string(),
        }
    }

    /// Whether there's enough to start: a key, for Local an address, or Projord's AI.
    pub fn connected(&self) -> bool {
        self.own_connected() || self.uses_projord()
    }

    /// The chosen service is the person's own: a key, or for Local an address.
    pub fn own_connected(&self) -> bool {
        match self.provider {
            Provider::Local => !self.local_url.trim().is_empty(),
            p => self.keys.get(&p).is_some_and(|k| !k.trim().is_empty()),
        }
    }

    /// Whether any AI of the person's own is set up: a saved key for any service, or a model on
    /// this computer that was chosen.
    pub fn has_own_ai(&self) -> bool {
        self.own_connected() || self.keys.values().any(|k| !k.trim().is_empty())
    }

    /// Panoram's own free model is the AI chosen (free_model.rs), which does only questions and
    /// one-step commands (free_split.rs).
    pub fn free_model_chosen(&self) -> bool {
        self.provider == Provider::Local && self.free_model && self.local_start.is_none()
    }

    /// With the free model chosen: the person's own AI key's settings, for tasks on the computer
    /// (free_split.rs). The first saved key, in the order the services are offered.
    pub fn task_key(&self) -> Option<RunSettings> {
        if !self.free_model_chosen() {
            return None;
        }
        let p = Provider::ALL.into_iter().find(|p| *p != Provider::Local && self.keys.get(p).is_some_and(|k| !k.trim().is_empty()))?;
        let mut c = self.clone();
        c.provider = p;
        Some(c.run_settings())
    }

    /// Projord's AI is used: there's no AI key or local model of their own (their own always
    /// wins, and is never counted) and [`without_own_ai`] picks it. Cheap: called every frame.
    pub fn uses_projord(&self) -> bool {
        !self.has_own_ai() && without_own_ai(crate::account::is_signed_in()) == NoOwnAi::Projord
    }
}

/// What a person with no AI key or local model of their own gets.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum NoOwnAi {
    /// Setup by voice: connect an AI service or a model on this computer (connect.rs).
    Connect,
    /// Projord's AI, counted against their Projord usage (projord.rs).
    Projord,
}

/// The one place that decides what a person with nothing of their own connected gets.
///
/// Decided by the owner (Dec 20, 2026): Projord's AI for anyone signed in, which itself uses the
/// model on this computer for simple requests when one is installed (projord.rs `pick`). Without
/// an account, setup by voice, as before.
pub fn without_own_ai(signed_in: bool) -> NoOwnAi {
    if signed_in {
        NoOwnAi::Projord
    } else {
        NoOwnAi::Connect
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The free model chosen with a key saved: tasks go to the key's service (free_split.rs).
    #[test]
    fn tasks_go_to_a_saved_key() {
        let mut cfg = Config::default();
        cfg.provider = Provider::Local;
        cfg.local_url = "http://127.0.0.1:41780/v1".into();
        assert!(cfg.task_key().is_none(), "not the free model");
        cfg.free_model = true;
        assert!(cfg.free_model_chosen() && cfg.task_key().is_none(), "no key saved");
        cfg.keys.insert(Provider::Gemini, " AIza-test ".into());
        cfg.keys.insert(Provider::OpenRouter, String::new());
        let k = cfg.task_key().expect("the Gemini key");
        assert_eq!((k.provider, k.api_key.as_str(), k.projord), (Provider::Gemini, "AIza-test", false));
        assert!(k.fast_model.is_some(), "Auto: quick commands on the key's fast model");
        cfg.provider = Provider::Gemini;
        assert!(cfg.task_key().is_none(), "a key chosen does everything, as before");
    }

    #[test]
    fn own_ai_always_wins() {
        let mut cfg = Config::default();
        cfg.keys.insert(Provider::Gemini, "AIza-test".into());
        assert!(cfg.has_own_ai() && !cfg.uses_projord(), "a saved key is never replaced by Projord's AI");
        cfg.keys.clear();
        cfg.provider = Provider::Local;
        cfg.local_url = "http://localhost:11434/v1".into();
        assert!(cfg.has_own_ai() && !cfg.uses_projord(), "nor a chosen local model");
        // A model file Panoram found and runs is the person's own, with no free-model limits.
        cfg.free_model = true;
        assert!(cfg.free_model_chosen());
        cfg.local_start = Some(LocalStart::File { model: "C:/m/llama.gguf".into(), mmproj: None });
        assert!(!cfg.free_model_chosen());
        let back: Config = serde_json::from_str(&serde_json::to_string(&cfg).unwrap()).unwrap();
        assert_eq!(back.local_start, cfg.local_start, "kept across restarts");
        assert_eq!(without_own_ai(false), NoOwnAi::Connect, "no account, no Projord AI");
        assert_eq!(without_own_ai(true), NoOwnAi::Projord);
    }
}

fn default_language() -> String {
    "en".to_string()
}

fn yes() -> bool {
    true
}

fn default_voice() -> String {
    crate::voices::DEFAULT_VOICE.to_string()
}

#[cfg(not(feature = "local-servers"))]
pub fn app_dir() -> PathBuf {
    dirs::data_local_dir()
        .unwrap_or_else(|| PathBuf::from("."))
        .join("Panoram")
}

/// The local test copy's own folder, apart from the normal copy's (local_servers.rs).
#[cfg(feature = "local-servers")]
pub fn app_dir() -> PathBuf {
    match crate::local_servers::APP_DIR {
        Some(dir) => PathBuf::from(dir),
        None => dirs::data_local_dir().unwrap_or_else(|| PathBuf::from(".")).join(crate::local_servers::APP_NAME),
    }
}

pub fn config_path() -> PathBuf {
    app_dir().join("config.json")
}

/// On macOS and Linux, makes Panoram's data folder (settings, logs, history, notes, Training
/// Program clips waiting to upload) readable by this user only (0700), whatever the system's
/// default. Windows already keeps each user's %LOCALAPPDATA% to them.
pub fn keep_folder_private() {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let dir = app_dir();
        if std::fs::create_dir_all(&dir).is_ok() {
            let _ = std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700));
        }
    }
}

pub fn models_dir() -> PathBuf {
    app_dir().join("models")
}

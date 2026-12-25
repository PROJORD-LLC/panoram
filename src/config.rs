//! Persistent settings: everything Panoram keeps in config.json.

use serde::{Deserialize, Serialize};
use std::path::PathBuf;

/// Who answers a request: a company whose models Projord's relay carries (projord.rs `ROUTES`),
/// each in its own request format, or Projord's own model. Panoram reaches every one of them only
/// through the relay, with the Projord sign-in.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Debug, Default)]
pub enum Provider {
    #[default]
    Anthropic,
    OpenAI,
    Gemini,
    /// Projord's own model, hosted by Projord and reached through Projord's relay (projord.rs), in
    /// the OpenAI Chat Completions format. On unless `Config::projord_model_off` is set.
    Projord,
}

impl Provider {
    pub fn label(self) -> &'static str {
        match self {
            Provider::Anthropic => "Anthropic (Claude)",
            Provider::OpenAI => "OpenAI",
            Provider::Gemini => "Google Gemini",
            Provider::Projord => "Projord's own model",
        }
    }

    /// Speaks the OpenAI Chat Completions format (Projord's own model).
    pub fn is_compatible(self) -> bool {
        matches!(self, Provider::Projord)
    }
}

#[derive(Clone, Serialize, Deserialize, Default)]
pub struct Config {
    /// Own AI keys earlier versions kept in config.json where there was no credential store. Read
    /// only to delete them (keys.rs), never written.
    #[serde(default, rename = "keys", skip_serializing)]
    pub old_keys: std::collections::HashMap<String, String>,
    /// Which own AI keys earlier versions kept in the credential store, until they're deleted from
    /// it (keys.rs).
    #[serde(default, rename = "stored_keys", skip_serializing_if = "Vec::is_empty")]
    pub old_stored_keys: Vec<String>,
    /// The free model on this computer earlier versions ran (`free_model`, `local_start`): read only
    /// to stop and remove it (keys.rs), never written.
    #[serde(default, rename = "free_model", skip_serializing)]
    pub old_free_model: bool,
    #[serde(default, rename = "local_start", skip_serializing)]
    pub old_local_start: Option<serde_json::Value>,
    /// Pano still has to say that Panoram now works only through Projord's AI, to someone whose
    /// own AI key or model on this computer was removed (keys.rs).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub old_ai_notice: bool,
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
        5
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
    /// The strong action model, or the one the user picked.
    pub agent_model: String,
    /// Auto: the fast action model for quick commands (`agent_model` takes the rest). None when
    /// the user picked an action model.
    pub fast_model: Option<String>,
    pub router_model: String,
    /// Projord's AI: `provider` through Projord's relay (projord.rs), with the Projord sign-in,
    /// counted against the account's usage. True for every request Panoram makes to an AI.
    pub projord: bool,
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
        // Own AI keys and the free model from earlier versions are removed (keys.rs).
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

    /// Writes config.json.
    fn write(&self) {
        let path = config_path();
        if let Some(dir) = path.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        if let Ok(s) = serde_json::to_string_pretty(self) {
            let _ = std::fs::write(path, s);
        }
    }

    pub fn run_settings(&self) -> RunSettings {
        // Projord's AI picks the model for each request by level (projord.rs `chain`). These name
        // one model at one company, the everyday level's first, so anything that uses them
        // directly sends a request the relay understands.
        use crate::projord::{route, settings_for, Level};
        settings_for(route(Level::Everyday))
    }

    /// Whether there's an AI to start with: Projord's AI, for someone signed in to a Projord
    /// account. Cheap: called every frame.
    pub fn connected(&self) -> bool {
        crate::account::is_signed_in()
    }

    /// Setup is finished: the terms agreed, and the Projord account signed in, or waiting to be
    /// made when the connection is back (account.rs), or signed out on purpose, or set to be
    /// deleted (no new account is made meanwhile). Cheap: called every frame.
    pub fn set_up(&self) -> bool {
        self.terms_accepted()
            && (self.connected() || crate::account::waiting() || crate::account::signed_out_by_choice() || crate::account::deletion_pending())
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
    crate::user_dirs::data_local_dir()
        .unwrap_or_else(|| PathBuf::from("."))
        .join("Panoram")
}

/// The local test copy's own folder, apart from the normal copy's (local_servers.rs).
#[cfg(feature = "local-servers")]
pub fn app_dir() -> PathBuf {
    match crate::local_servers::APP_DIR {
        // Tests keep their own folder (user_dirs.rs), whatever the build names.
        Some(dir) if !cfg!(test) => PathBuf::from(dir),
        _ => crate::user_dirs::data_local_dir().unwrap_or_else(|| PathBuf::from(".")).join(crate::local_servers::APP_NAME),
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
    downloads_dir().join("models")
}

/// Names, under tests, a Panoram folder whose downloaded models/ tests may read, such as the real
/// one (%LOCALAPPDATA%\Panoram). Nothing else of that folder is reached (user_dirs.rs); the
/// speech engine's runtime, built into Panoram, is unpacked into the tests' own folder.
#[cfg_attr(not(test), allow(dead_code))]
pub const TEST_DOWNLOADS: &str = "PANORAM_TEST_DOWNLOADS_DIR";

/// Where the downloaded models are: the app folder, or under tests the folder
/// [`TEST_DOWNLOADS`] names, else the tests' own (with none in it).
fn downloads_dir() -> PathBuf {
    #[cfg(test)]
    if let Some(dir) = std::env::var_os(TEST_DOWNLOADS).filter(|d| !d.is_empty()) {
        return PathBuf::from(dir);
    }
    app_dir()
}

//! Panoram works only through Projord's AI (owner, Dec 25, 2026). Earlier versions could also use
//! a person's own AI key (Anthropic, OpenAI, Google Gemini or OpenRouter), kept in the system's
//! credential store (vault.rs, one entry per service) or, with no store, in config.json, and a
//! model on this computer (the free model Panoram downloaded, or one it found).
//!
//! The first time this version reads config.json, everything of that is removed: each stored key
//! is deleted from the credential store, any key in the file is left out when the file is written
//! again, and the settings for the model on this computer go (items.rs removes its files). Pano
//! then says once that Panoram now works through a free Projord account ([`set_voice`]).

use crate::config::Config;
use crate::ui_state::{Tone, UiHandle};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;

/// The credential store entry an earlier version kept a service's key under, by the name
/// config.json listed it with (`stored_keys`).
fn entry_name(service: &str) -> Option<&'static str> {
    Some(match service {
        "Anthropic" => "api-key-anthropic",
        "OpenAI" => "api-key-openai",
        "Gemini" => "api-key-gemini",
        "OpenRouter" => "api-key-openrouter",
        _ => return None,
    })
}

/// What earlier versions kept that this one removes: true when there was any, and config.json is
/// written again without it. A store that can't be reached this session keeps its listing, so
/// the key is deleted the next time.
pub fn after_load(cfg: &mut Config) -> bool {
    let had_key = cfg.old_keys.values().any(|k| !k.trim().is_empty()) || !cfg.old_stored_keys.is_empty();
    let had_local = cfg.old_free_model || cfg.old_local_start.is_some();
    if !had_key && !had_local {
        return false;
    }
    for k in cfg.old_keys.values() {
        crate::logs::hide(k);
    }
    cfg.old_keys.clear();
    cfg.old_stored_keys.retain(|s| match entry_name(s) {
        Some(name) => crate::vault::delete(name).is_err(),
        None => false,
    });
    cfg.old_free_model = false;
    cfg.old_local_start = None;
    if cfg.old_stored_keys.is_empty() {
        cfg.old_ai_notice = true;
        crate::logs::append("keys", "removed the own AI key or model on this computer earlier versions used");
    }
    true
}

/// Said once to someone whose own AI was removed, signed in to Projord already.
pub const SIGNED_IN: &str = "Panoram now works only with Projord's AI, so I've removed your own AI from this computer. Your Projord account carries on as before.";
/// Said once with the account made for them (engine.rs `account_by_voice`).
pub const MADE: &str = "Panoram now works only with Projord's AI, so I've removed your own AI from this computer and made you a free Projord account. If you already have one, I can use that one instead.";

static STARTED: AtomicBool = AtomicBool::new(false);
static TOLD: AtomicBool = AtomicBool::new(false);
static TO_MARK: AtomicBool = AtomicBool::new(false);
static VOICE: Mutex<Option<(UiHandle, crate::voice::Speak)>> = Mutex::new(None);

/// Called with the engine's voice (engine.rs, at start): said at the first quiet moment, if due.
pub fn set_voice(ui: &UiHandle, speak: &crate::voice::Speak) {
    if TOLD.load(Ordering::SeqCst) {
        return;
    }
    if let Ok(mut v) = VOICE.lock() {
        *v = Some((ui.clone(), speak.clone()));
    }
    if !STARTED.swap(true, Ordering::SeqCst) {
        if !crate::config::Config::load().old_ai_notice {
            TOLD.store(true, Ordering::SeqCst);
            return;
        }
        crate::moments::on_quiet(say);
    }
}

fn say() {
    if TOLD.load(Ordering::SeqCst) || crate::voice::speaking_now() {
        return;
    }
    // Without the account, setup's account step says it (engine.rs `account_by_voice`).
    if !crate::account::is_signed_in() {
        return;
    }
    let Some((ui, speak)) = VOICE.lock().ok().and_then(|v| v.clone()) else { return };
    let shown = ui.captions().get_full();
    if ui.captions().is_busy() || shown.pinned || shown.tone == Tone::Confirm || TOLD.swap(true, Ordering::SeqCst) {
        return;
    }
    ui.message(SIGNED_IN);
    let _ = speak.send(SIGNED_IN.to_string());
    TO_MARK.store(true, Ordering::SeqCst);
}

/// Said some other way (with the account made, engine.rs): not said again.
pub fn told() {
    TOLD.store(true, Ordering::SeqCst);
    TO_MARK.store(true, Ordering::SeqCst);
}

/// Whether it was just said: the window clears `old_ai_notice` and saves (once).
pub fn take_told() -> bool {
    TO_MARK.swap(false, Ordering::SeqCst)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::vault::store;

    /// Keys from before go from the store and the file, and the settings load with nothing else
    /// lost; Pano then has one thing to say.
    #[test]
    fn removes_what_earlier_versions_kept() {
        store::set_available(true);
        crate::vault::set("api-key-gemini", "AIza-test-123").unwrap();
        crate::vault::set("api-key-openrouter", "sk-or-test").unwrap();
        let old = r#"{"provider":"OpenRouter","keys":{"OpenAI":"sk-test-456"},"stored_keys":["Gemini","OpenRouter"],"agent_models":{"OpenRouter":"a/b"},"free_model":true,"local_url":"http://127.0.0.1:41780/v1","accepted_terms":5}"#;
        let mut cfg: Config = serde_json::from_str(old).unwrap();
        assert_eq!(cfg.accepted_terms, 5);
        assert!(after_load(&mut cfg), "the file is written again");
        assert_eq!(store::peek("api-key-gemini"), None);
        assert_eq!(store::peek("api-key-openrouter"), None);
        assert!(cfg.old_ai_notice);
        let text = serde_json::to_string(&cfg).unwrap();
        for gone in ["sk-test-456", "stored_keys", "\"keys\"", "free_model", "OpenRouter"] {
            assert!(!text.contains(gone), "{gone} in {text}");
        }
        let mut next: Config = serde_json::from_str(&text).unwrap();
        assert!(!after_load(&mut next), "nothing more to do");
        assert!(next.old_ai_notice, "still to be said");
    }

    /// The store can't be reached this session: the listing stays, so the key goes next time.
    #[test]
    fn store_away_for_a_session() {
        store::set_available(false);
        let mut cfg: Config = serde_json::from_str(r#"{"stored_keys":["Anthropic"]}"#).unwrap();
        assert!(after_load(&mut cfg));
        assert_eq!(cfg.old_stored_keys, ["Anthropic"]);
        assert!(!cfg.old_ai_notice, "not said until it's gone");
        store::set_available(true);
        assert!(after_load(&mut cfg));
        assert!(cfg.old_stored_keys.is_empty() && cfg.old_ai_notice);
    }

    /// Someone who never had their own AI: nothing happens, nothing is said.
    #[test]
    fn nothing_for_everyone_else() {
        let mut cfg: Config = serde_json::from_str(r#"{"accepted_terms":5}"#).unwrap();
        assert!(!after_load(&mut cfg) && !cfg.old_ai_notice);
    }
}

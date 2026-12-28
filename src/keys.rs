//! Settings for the AI that version 0.5.2 kept, carried into this one. A key 0.5.2 kept in the
//! system's credential store (vault.rs, one entry per service, listed in `stored_keys`) stays,
//! under the same entry, and the service it was used with stays chosen (own_ai.rs). What this
//! version has no use for goes: a key 0.5.2 kept in config.json where there was no credential
//! store (left out unread when the file is written again), the free model Panoram downloaded
//! (items.rs removes its files) and the address of a model on this computer, which is paired again
//! with a spoken yes (local.rs). Pano then says once that it was removed ([`set_voice`]).

use crate::config::Config;
use crate::own_ai::Kind;
use crate::ui_state::{Tone, UiHandle};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;

/// Carries 0.5.2's AI settings over: true when there were any, and config.json is written again.
pub fn after_load(cfg: &mut Config) -> bool {
    let provider = cfg.old_provider.take();
    let had_file_key = cfg.old_keys.take().is_some();
    let had_local = std::mem::take(&mut cfg.old_free_model) | cfg.old_local_start.take().is_some();
    if provider.is_none() && !had_file_key && !had_local {
        return false;
    }
    cfg.stored_keys.retain(|s| Kind::from_stored_name(s).is_some());
    let mut lost = had_file_key || had_local;
    match provider.as_deref() {
        // Already chosen in this version: left as it is.
        _ if cfg.ai_asked => {}
        None | Some("Projord") => {}
        Some(name) => match Kind::from_stored_name(name) {
            Some(k) if cfg.has_key(k) => {
                cfg.own_ai = Some(k);
                cfg.ai_asked = true;
                crate::logs::append("keys", &format!("kept the {} key version 0.5.2 used", k.name()));
            }
            // A key that was in config.json, or a model on this computer: chosen again by voice.
            _ => lost = true,
        },
    }
    if lost {
        cfg.old_ai_notice = true;
        crate::logs::append("keys", "removed the AI settings from version 0.5.2 this version doesn't use");
    }
    true
}

/// Said once to someone whose earlier AI settings were removed, signed in to Projord already.
pub const SIGNED_IN: &str = "This version can't use the AI you set up before, so I've removed it. You can choose Projord's AI or your own again any time.";
/// Said once with the account made for them (engine/setup.rs `account_by_voice`).
pub const MADE: &str = "This version can't use the AI you set up before, so I've removed it and made you a free Projord account. If you already have one, I can use that one instead.";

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

    /// 0.5.2 used a key from the credential store: it stays chosen, and nothing is said.
    #[test]
    fn keeps_a_stored_key() {
        let old = r#"{"provider":"OpenRouter","stored_keys":["Gemini","OpenRouter"],"agent_models":{"OpenRouter":"a/b"},"accepted_terms":5}"#;
        let mut cfg: Config = serde_json::from_str(old).unwrap();
        assert!(after_load(&mut cfg), "the file is written again");
        assert_eq!(cfg.own_ai, Some(Kind::OpenRouter));
        assert!(cfg.own_ready() && cfg.ai_asked && !cfg.old_ai_notice);
        assert_eq!(cfg.accepted_terms, 5);
        let text = serde_json::to_string(&cfg).unwrap();
        assert!(!text.contains("provider"), "{text}");
        let mut next: Config = serde_json::from_str(&text).unwrap();
        assert!(!after_load(&mut next), "nothing more to do");
        assert_eq!(next.own_ai, Some(Kind::OpenRouter));
    }

    /// A key kept in config.json, and the free model: left out unread, and said once.
    #[test]
    fn drops_what_this_version_does_not_use() {
        let old = r#"{"provider":"OpenAI","keys":{"OpenAI":"sk-test-456"},"free_model":true,"local_start":{"program":"x"}}"#;
        let mut cfg: Config = serde_json::from_str(old).unwrap();
        assert!(after_load(&mut cfg));
        assert_eq!(cfg.own_ai, None);
        assert!(cfg.old_ai_notice && !cfg.ai_asked);
        let text = serde_json::to_string(&cfg).unwrap();
        for gone in ["sk-test-456", "\"keys\"", "free_model", "local_start", "provider"] {
            assert!(!text.contains(gone), "{gone} in {text}");
        }
    }

    /// Someone who used Projord's AI, or never had settings from 0.5.2: nothing is said.
    #[test]
    fn nothing_for_everyone_else() {
        let mut cfg: Config = serde_json::from_str(r#"{"provider":"Projord","accepted_terms":5}"#).unwrap();
        assert!(after_load(&mut cfg) && !cfg.old_ai_notice && cfg.own_ai.is_none());
        let mut cfg: Config = serde_json::from_str(r#"{"accepted_terms":5}"#).unwrap();
        assert!(!after_load(&mut cfg) && !cfg.old_ai_notice);
    }
}

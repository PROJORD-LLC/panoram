//! The person's own AI keys (Anthropic, OpenAI, Google, OpenRouter) are kept in the system's
//! credential store (vault.rs), one entry per service, not in config.json. config.json lists only
//! which services have one (`stored_keys`). In memory, [`Config::keys`] holds them as before, so
//! everything that reads `cfg.keys` works unchanged.
//!
//! Keys saved in config.json by earlier versions move to the store the first time this version
//! reads the file: each is written, read back and compared, and only then left out of the file.
//!
//! Where there's no credential store (some Linux setups have no Secret Service running), keys stay
//! in config.json as they always were, and the log says so once.

use crate::config::{Config, Provider};
use crate::vault;

/// The credential store entry for a service's key.
pub fn entry_name(p: Provider) -> &'static str {
    match p {
        Provider::Anthropic => "api-key-anthropic",
        Provider::OpenAI => "api-key-openai",
        Provider::Gemini => "api-key-gemini",
        Provider::OpenRouter => "api-key-openrouter",
        Provider::Local => "api-key-local",
        // Projord's own model goes through the Projord sign-in, never a key of its own.
        Provider::Projord => "api-key-projord",
    }
}

fn set(k: Option<&String>) -> Option<&String> {
    k.filter(|k| !k.trim().is_empty())
}

/// Right after config.json is read: fills in the keys the store holds, and moves any key still
/// in the file into the store. True when the file should be written again without them.
pub fn after_load(cfg: &mut Config) -> bool {
    let in_file: Vec<(Provider, String)> = cfg.keys.iter().filter(|(_, k)| !k.trim().is_empty()).map(|(p, k)| (*p, k.clone())).collect();
    let mut rewrite = false;
    for p in cfg.stored_keys.clone() {
        if cfg.keys.contains_key(&p) {
            // Also in the file (written while the store was away): the file's is newer.
            continue;
        }
        match vault::get(entry_name(p)) {
            Ok(Some(k)) => {
                cfg.keys.insert(p, k);
            }
            // Gone from the store (deleted outside Panoram): not set any more.
            Ok(None) => {
                cfg.stored_keys.retain(|q| *q != p);
                rewrite = true;
            }
            // The store can't be reached this session: the key is missing until it can.
            Err(_) => {}
        }
    }
    for (p, k) in in_file {
        if p.needs_key() && vault::set(entry_name(p), &k).is_ok() {
            if !cfg.stored_keys.contains(&p) {
                cfg.stored_keys.push(p);
            }
            rewrite = true;
        }
    }
    rewrite
}

/// The copy of `cfg` that's written to config.json: keys the store took are left out and listed
/// in `stored_keys`; a key the store couldn't take stays in the file, as before.
pub fn for_file(cfg: &Config) -> Config {
    let mut out = cfg.clone();
    out.keys.clear();
    let mut stored = vec![];
    for p in Provider::ALL.into_iter().filter(|p| p.needs_key()) {
        match set(cfg.keys.get(&p)) {
            Some(k) => match vault::set(entry_name(p), k) {
                Ok(()) => stored.push(p),
                Err(_) => {
                    out.keys.insert(p, k.clone());
                }
            },
            // Removed: deleted from the store too. Only touched when the file says it's there, so
            // someone who never saved a key never has the store asked.
            None if cfg.stored_keys.contains(&p) => {
                if vault::delete(entry_name(p)).is_err() {
                    // Can't tell this session; asked again next time.
                    stored.push(p);
                }
            }
            None => {}
        }
    }
    out.stored_keys = stored;
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::vault::store;

    fn file(cfg: &Config) -> serde_json::Value {
        serde_json::to_value(for_file(cfg)).unwrap()
    }

    /// A file from before: its keys move to the store, read back the same, and leave the file.
    #[test]
    fn migrates_keys_from_the_file() {
        store::set_available(true);
        let old = r#"{"provider":"Gemini","keys":{"Gemini":"AIza-test-123","OpenAI":"sk-test-456","Anthropic":"  "}}"#;
        let mut cfg: Config = serde_json::from_str(old).unwrap();
        assert!(after_load(&mut cfg), "the file is written again");
        assert_eq!(store::peek("api-key-gemini").as_deref(), Some("AIza-test-123"));
        assert_eq!(store::peek("api-key-openai").as_deref(), Some("sk-test-456"));
        assert_eq!(store::peek("api-key-anthropic"), None, "a blank key isn't stored");
        assert!(cfg.own_connected(), "still connected after the move");
        assert_eq!(cfg.run_settings().api_key, "AIza-test-123");

        // What's written: no key, only which are set.
        let written = file(&cfg);
        let text = written.to_string();
        assert!(!text.contains("AIza-test-123") && !text.contains("sk-test-456"), "{text}");
        assert!(written.get("keys").is_none_or(|k| k.as_object().is_some_and(|o| o.is_empty())), "{text}");
        let mut listed: Vec<String> = serde_json::from_value(written["stored_keys"].clone()).unwrap();
        listed.sort();
        assert_eq!(listed, ["Gemini", "OpenAI"]);

        // The next session reads them from the store.
        crate::vault::reset_session();
        let mut next: Config = serde_json::from_value(written).unwrap();
        assert!(!after_load(&mut next), "nothing more to move");
        assert_eq!(next.keys.get(&Provider::Gemini).map(String::as_str), Some("AIza-test-123"));
        assert_eq!(next.keys.get(&Provider::OpenAI).map(String::as_str), Some("sk-test-456"));
        assert!(next.own_connected());
    }

    /// No credential store (a Linux setup without the Secret Service): keys stay in the file, as
    /// before, nothing fails, and they move once the store is back.
    #[test]
    fn no_store_keeps_the_file() {
        store::set_available(false);
        let old = r#"{"provider":"OpenRouter","keys":{"OpenRouter":"sk-or-test"}}"#;
        let mut cfg: Config = serde_json::from_str(old).unwrap();
        assert!(!after_load(&mut cfg), "nothing moved");
        assert!(cfg.own_connected());
        let written = file(&cfg);
        assert_eq!(written["keys"]["OpenRouter"], "sk-or-test", "kept in the file");
        assert!(written.get("stored_keys").is_none());

        store::set_available(true);
        let mut later: Config = serde_json::from_value(written).unwrap();
        assert!(after_load(&mut later));
        assert_eq!(store::peek("api-key-openrouter").as_deref(), Some("sk-or-test"));
        assert!(!file(&later).to_string().contains("sk-or-test"));
    }

    /// The file lists a key but the store can't be reached this session: the key is missing for
    /// now, and the listing stays so it comes back when the store does.
    #[test]
    fn store_away_for_a_session() {
        store::set_available(true);
        let mut cfg = Config::default();
        cfg.provider = Provider::Anthropic;
        cfg.keys.insert(Provider::Anthropic, "sk-ant-test".into());
        let written = file(&cfg);

        store::set_available(false);
        let mut away: Config = serde_json::from_value(written.clone()).unwrap();
        after_load(&mut away);
        assert!(!away.own_connected(), "no key this session");
        assert_eq!(file(&away)["stored_keys"], serde_json::json!(["Anthropic"]), "still listed");

        store::set_available(true);
        let mut back: Config = serde_json::from_value(written).unwrap();
        after_load(&mut back);
        assert!(back.own_connected());
    }

    /// Clearing a key deletes it from the store; changing one replaces it.
    #[test]
    fn change_and_remove() {
        store::set_available(true);
        let mut cfg = Config::default();
        cfg.keys.insert(Provider::OpenAI, "sk-one".into());
        cfg = serde_json::from_value(file(&cfg)).unwrap();
        after_load(&mut cfg);
        cfg.keys.insert(Provider::OpenAI, "sk-two".into());
        cfg = serde_json::from_value(file(&cfg)).unwrap();
        crate::vault::reset_session();
        after_load(&mut cfg);
        assert_eq!(store::peek("api-key-openai").as_deref(), Some("sk-two"));
        cfg.keys.insert(Provider::OpenAI, String::new());
        let written = file(&cfg);
        assert_eq!(store::peek("api-key-openai"), None, "deleted from the store");
        assert!(written.get("stored_keys").is_none());
    }
}

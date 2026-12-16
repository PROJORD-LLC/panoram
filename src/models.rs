//! The models each AI service offers, for the model dropdowns. Fetched from the service's own
//! model list with the user's key, so the choices stay current without an app update, and only
//! include models that key can use.

use crate::config::Provider;
use anyhow::Result;
use serde_json::Value;
use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;

#[derive(Clone, PartialEq)]
pub enum List {
    Loading,
    /// Model ids, newest first.
    Ready(Vec<String>),
    Failed,
}

/// The fetched lists, one per service, each tied to the key it was fetched with.
#[derive(Clone, Default)]
pub struct Catalog {
    lists: Arc<Mutex<HashMap<Provider, (String, List)>>>,
}

impl Catalog {
    /// The list for this service and key. Starts fetching it (in the background) the first time
    /// it's asked for, and again when the key changes.
    pub fn get(&self, p: Provider, key: &str, ctx: &eframe::egui::Context) -> Option<List> {
        let key = key.trim();
        // Too short to be a real key: someone is still typing or pasting it.
        if key.len() < 20 {
            return None;
        }
        let mut lists = self.lists.lock().ok()?;
        if let Some((k, list)) = lists.get(&p) {
            if k == key {
                return Some(list.clone());
            }
        }
        lists.insert(p, (key.to_string(), List::Loading));
        let (me, key, ctx) = (self.clone(), key.to_string(), ctx.clone());
        std::thread::spawn(move || {
            let list = fetch(p, &key).map(List::Ready).unwrap_or(List::Failed);
            if let Ok(mut lists) = me.lists.lock() {
                // Only if the key wasn't changed again meanwhile.
                if lists.get(&p).is_some_and(|(k, _)| *k == key) {
                    lists.insert(p, (key, list));
                }
            }
            ctx.request_repaint();
        });
        Some(List::Loading)
    }
}

fn fetch(p: Provider, key: &str) -> Result<Vec<String>> {
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .timeout_global(Some(Duration::from_secs(20)))
        .build()
        .into();
    let v: Value = match p {
        Provider::Anthropic => agent
            .get("https://api.anthropic.com/v1/models?limit=1000")
            .header("x-api-key", key)
            .header("anthropic-version", crate::llm::ANTHROPIC_VERSION)
            .call()?
            .body_mut()
            .read_json()?,
        Provider::OpenAI => agent
            .get("https://api.openai.com/v1/models")
            .header("Authorization", &format!("Bearer {key}"))
            .call()?
            .body_mut()
            .read_json()?,
        Provider::Gemini => agent
            .get("https://generativelanguage.googleapis.com/v1beta/models?pageSize=1000")
            .header("x-goog-api-key", key)
            .call()?
            .body_mut()
            .read_json()?,
    };
    Ok(parse(p, &v))
}

/// Picks the chat models out of a service's model list, newest first.
fn parse(p: Provider, v: &Value) -> Vec<String> {
    let items = v["data"].as_array().or_else(|| v["models"].as_array()).cloned().unwrap_or_default();
    let mut out: Vec<(i64, String)> = Vec::new();
    for (i, m) in items.iter().enumerate() {
        let (id, ok, created) = match p {
            // Already newest first.
            Provider::Anthropic => {
                let id = m["id"].as_str().unwrap_or_default().to_string();
                (id.clone(), id.starts_with("claude-"), -(i as i64))
            }
            Provider::OpenAI => {
                let id = m["id"].as_str().unwrap_or_default().to_string();
                const NOT_CHAT: [&str; 10] =
                    ["audio", "realtime", "tts", "transcribe", "search", "image", "instruct", "embedding", "moderation", "whisper"];
                let ok = id.starts_with("gpt-") && !NOT_CHAT.iter().any(|w| id.contains(w));
                (id, ok, m["created"].as_i64().unwrap_or(0))
            }
            Provider::Gemini => {
                let id = m["name"].as_str().unwrap_or_default().trim_start_matches("models/").to_string();
                let generates = m["supportedGenerationMethods"]
                    .as_array()
                    .is_some_and(|a| a.iter().any(|x| x == "generateContent"));
                const NOT_CHAT: [&str; 5] = ["tts", "image", "embedding", "live", "audio"];
                let ok = id.starts_with("gemini-") && generates && !NOT_CHAT.iter().any(|w| id.contains(w));
                (id, ok, -(i as i64))
            }
        };
        if ok && !out.iter().any(|(_, x)| *x == id) {
            out.push((created, id));
        }
    }
    out.sort_by(|a, b| b.0.cmp(&a.0));
    out.into_iter().map(|(_, id)| id).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn keeps_chat_models_newest_first() {
        let openai = json!({"data": [
            {"id": "gpt-6-luna", "created": 2},
            {"id": "gpt-6.3-astra", "created": 3},
            {"id": "gpt-6-realtime", "created": 4},
            {"id": "text-embedding-4", "created": 5},
        ]});
        assert_eq!(parse(Provider::OpenAI, &openai), ["gpt-6.3-astra", "gpt-6-luna"]);

        let gemini = json!({"models": [
            {"name": "models/gemini-3.8-flash", "supportedGenerationMethods": ["generateContent"]},
            {"name": "models/gemini-embedding-2", "supportedGenerationMethods": ["embedContent"]},
            {"name": "models/gemini-3.8-flash-tts", "supportedGenerationMethods": ["generateContent"]},
        ]});
        assert_eq!(parse(Provider::Gemini, &gemini), ["gemini-3.8-flash"]);

        let anthropic = json!({"data": [{"id": "claude-opus-5-5"}, {"id": "claude-haiku-5-5"}]});
        assert_eq!(parse(Provider::Anthropic, &anthropic), ["claude-opus-5-5", "claude-haiku-5-5"]);
    }
}

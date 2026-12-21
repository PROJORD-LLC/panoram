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
    /// The list for this service and key (for Local: the server's address). Starts fetching it
    /// (in the background) the first time it's asked for, and again when the key changes.
    pub fn get(&self, p: Provider, key: &str, ctx: &eframe::egui::Context) -> Option<List> {
        let key = key.trim();
        // Too short to be a real key: someone is still typing or pasting it.
        if (p.needs_key() && key.len() < 20) || key.is_empty() {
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

/// The models this service offers this key (for Local: the server's address), newest first.
pub fn list(p: Provider, key: &str) -> Result<Vec<String>> {
    fetch(p, key)
}

/// Whether the service accepts the key (its model list can be read with it).
pub fn check(p: Provider, key: &str) -> Result<()> {
    fetch(p, key).map(|_| ())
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
        // OpenRouter's list is public; the key isn't needed to read it.
        Provider::OpenRouter => agent
            .get(&format!("{}/models", crate::config::OPENROUTER_URL))
            .call()?
            .body_mut()
            .read_json()?,
        // Projord's own model is the only one on its route; nothing to ask.
        Provider::Projord => return Ok(vec![crate::projord::OWN_MODEL.to_string()]),
        // `key` is the local server's address here.
        // A server Panoram started wants the key Panoram gave it (local_trust.rs).
        Provider::Local => match crate::local_trust::key_for(key) {
            Some(k) => agent.get(&format!("{}/models", key.trim_end_matches('/'))).header("authorization", &format!("Bearer {k}")),
            None => agent.get(&format!("{}/models", key.trim_end_matches('/'))),
        }
            .call()?
            .body_mut()
            .read_json()?,
    };
    Ok(parse(p, &v))
}

/// The first model a local server lists (the one it has loaded, for llama.cpp and LM Studio).
pub fn first_local(base_url: &str) -> Option<String> {
    fetch(Provider::Local, base_url).ok()?.into_iter().next()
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
            // Models that can see the screen and use tools; not the half-price batch versions,
            // which answer hours later.
            Provider::OpenRouter => {
                let id = m["id"].as_str().unwrap_or_default().to_string();
                let has = |field: &Value, what: &str| field.as_array().is_some_and(|a| a.iter().any(|x| x == what));
                let ok = has(&m["architecture"]["input_modalities"], "image")
                    && has(&m["supported_parameters"], "tools")
                    && !id.ends_with(":batch");
                (id, ok, m["created"].as_i64().unwrap_or(0))
            }
            // Whatever the server has: it knows its own models. Its order is kept.
            Provider::Local | Provider::Projord => {
                let id = m["id"].as_str().unwrap_or_default().to_string();
                let ok = !id.is_empty() && !id.contains("embed");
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

        let vision_tools = json!({"input_modalities": ["text", "image"]});
        let openrouter = json!({"data": [
            {"id": "anthropic/claude-sonnet-5.5", "created": 3, "architecture": vision_tools, "supported_parameters": ["tools"]},
            {"id": "anthropic/claude-sonnet-5.5:batch", "created": 4, "architecture": vision_tools, "supported_parameters": ["tools"]},
            {"id": "z-ai/glm-5.3:free", "created": 5, "architecture": {"input_modalities": ["text"]}, "supported_parameters": ["tools"]},
            {"id": "google/gemma-4-31b-it:free", "created": 2, "architecture": vision_tools, "supported_parameters": ["tools"]},
        ]});
        assert_eq!(parse(Provider::OpenRouter, &openrouter), ["anthropic/claude-sonnet-5.5", "google/gemma-4-31b-it:free"]);

        let local = json!({"object": "list", "data": [{"id": "open-model:9b"}, {"id": "nomic-embed-text"}]});
        assert_eq!(parse(Provider::Local, &local), ["open-model:9b"]);
    }
}

//! Connector settings kept in the Projord account (owner, Dec 26, 2026). Each app and connector
//! Projord reviewed declares what can be set in the account's catalog (GET
//! /api/connectors/settings): name, type, allowed values, default, whether it's secret, and how
//! it's handed to the connector. The values live in the account, so they're the same on every
//! computer and can be changed on accounts.projord.com.
//!
//! - **Passing them** ([`passed`]): when Panoram starts a connector it reads that connector's
//!   values and sends each the way its declaration says: an HTTP header or a variable in the
//!   server's address. Panoram runs no MCP servers on the computer, so a declaration's `env` and
//!   `arg` (for such servers) have nothing to go to here.
//! - **Secret settings** (API keys) are sealed with the account key on the device that set them
//!   (e2e record `settings.<id>.<key>`). Panoram opens one only to hand it to the connector; it's
//!   never in what the AI sees, and the AI can't change one.
//! - **By voice**: Projord's own connector has `settings` and `change_setting` tools
//!   (builtin.rs). A change goes to the account (`PUT /api/settings/<key>`), which every
//!   computer follows; Panoram's own settings come back here at once (account_settings.rs).

use anyhow::{anyhow, bail, Result};
use serde::Deserialize;
use serde_json::{json, Map, Value};
use std::collections::HashMap;
use std::sync::Mutex;
use std::time::{Duration, Instant};

/// How long the declarations are kept before they're read again.
const DECLARED_KEPT: Duration = Duration::from_secs(3600);

/// What an app or connector declares (the account's `declarationsForProducts`).
#[derive(Deserialize, Clone, Debug, PartialEq)]
pub struct Declared {
    pub name: String,
    /// Where the service keeps its own settings, on its site.
    #[serde(default)]
    pub site: Option<String>,
    #[serde(default)]
    pub settings: Vec<Setting>,
}

#[derive(Deserialize, Clone, Debug, PartialEq)]
pub struct Setting {
    pub key: String,
    /// The account's settings key (None for a secret).
    #[serde(default)]
    pub stored_as: Option<String>,
    /// The e2e record a secret is sealed in (None for the rest).
    #[serde(default)]
    pub sealed_as: Option<String>,
    pub name: String,
    #[serde(rename = "type")]
    pub kind: String,
    #[serde(default)]
    pub secret: bool,
    #[serde(default)]
    pub default: Value,
    #[serde(default)]
    pub choices: Vec<Choice>,
    #[serde(default)]
    pub max: Option<usize>,
    #[serde(default)]
    pub pass: Option<Pass>,
}

#[derive(Deserialize, Clone, Debug, PartialEq)]
pub struct Choice {
    pub value: String,
    pub name: String,
}

/// How a setting is handed to its connector.
#[derive(Deserialize, Clone, Debug, PartialEq, Default)]
pub struct Pass {
    #[serde(default)]
    pub header: Option<String>,
    /// Put before the value in the header ("Bearer ").
    #[serde(default)]
    pub prefix: Option<String>,
    #[serde(default)]
    pub url_variable: Option<String>,
}

static DECLARED: Mutex<Option<(Instant, HashMap<String, Declared>)>> = Mutex::new(None);

/// Every declaration, from the account (kept an hour). Ok(None) when nobody is signed in.
fn declarations() -> Result<Option<HashMap<String, Declared>>> {
    if let Some((at, d)) = DECLARED.lock().ok().and_then(|g| g.clone()) {
        if at.elapsed() < DECLARED_KEPT {
            return Ok(Some(d));
        }
    }
    let Some(v) = get("/api/connectors/settings")? else { return Ok(None) };
    let d: HashMap<String, Declared> = serde_json::from_value(v["declared"].clone()).map_err(|e| anyhow!("the account's settings list didn't read ({e})"))?;
    if let Ok(mut g) = DECLARED.lock() {
        *g = Some((Instant::now(), d.clone()));
    }
    Ok(Some(d))
}

fn get(path: &str) -> Result<Option<Value>> {
    use crate::account::{api, Method};
    api(Method::Get, path, None)
        .unreachable(|e| anyhow!("couldn't reach your Projord account ({e})"))
        .no_message("Your Projord account didn't answer. Try again in a moment.")
        .json()
}

// ───────────────────────────── Passing them to a connector ─────────────────────────────

/// What a connector is started with: its address (variables filled in) and extra headers.
#[derive(Debug, Clone, PartialEq)]
pub struct Passed {
    pub url: String,
    pub headers: Vec<(String, String)>,
}

/// A value as text for a header or address.
fn as_text(v: &Value) -> Option<String> {
    match v {
        Value::String(s) if !s.is_empty() => Some(s.clone()),
        Value::Bool(b) => Some(b.to_string()),
        Value::Number(n) => Some(n.to_string()),
        _ => None,
    }
}

/// Fills in what the declaration passes: `values` by account key, `secrets` by record kind.
/// A setting with no value (and no default) is left out.
pub fn apply(d: &Declared, values: &Map<String, Value>, secrets: &HashMap<String, String>, url: &str) -> Passed {
    let mut out = Passed { url: url.to_string(), headers: vec![] };
    for s in &d.settings {
        let Some(pass) = &s.pass else { continue };
        let value = if s.secret {
            s.sealed_as.as_ref().and_then(|k| secrets.get(k)).cloned()
        } else {
            s.stored_as.as_ref().and_then(|k| values.get(k)).and_then(|v| v.get("value")).and_then(as_text).or_else(|| as_text(&s.default))
        };
        let Some(value) = value else { continue };
        if let Some(h) = &pass.header {
            out.headers.push((h.clone(), format!("{}{value}", pass.prefix.as_deref().unwrap_or(""))));
        }
        if let Some(var) = &pass.url_variable {
            out.url = out.url.replace(&format!("{{{var}}}"), &super::oauth::encode(&value));
        }
    }
    out
}

/// The address and headers connector `id` at `url` is started with. Anything that can't be read
/// (signed out, offline, the account key not on this computer) leaves the connector as it is,
/// with a note in the log.
pub fn passed(id: &str, url: &str) -> Passed {
    let plain = Passed { url: url.to_string(), headers: vec![] };
    match read_passed(id, url) {
        Ok(Some(p)) => p,
        Ok(None) => plain,
        Err(e) => {
            crate::logs::append("connectors", &format!("{id}: started without its settings: {e:#}"));
            plain
        }
    }
}

fn read_passed(id: &str, url: &str) -> Result<Option<Passed>> {
    let Some(all) = declarations()? else { return Ok(None) };
    let Some(d) = all.get(id) else { return Ok(None) };
    if !d.settings.iter().any(|s| s.pass.is_some()) {
        return Ok(None);
    }
    let values = if d.settings.iter().any(|s| s.pass.is_some() && !s.secret) {
        get("/api/settings")?.and_then(|v| v["settings"].as_object().cloned()).unwrap_or_default()
    } else {
        Map::new()
    };
    let mut secrets = HashMap::new();
    let wanted: Vec<&String> = d.settings.iter().filter(|s| s.secret && s.pass.is_some()).filter_map(|s| s.sealed_as.as_ref()).collect();
    if !wanted.is_empty() {
        let user = crate::account::signed_in().ok_or_else(|| anyhow!("nobody is signed in"))?;
        let key = match crate::e2e::account_key(&user.id)? {
            crate::e2e::AccountKey::Here(k) => k,
            _ => bail!("the account key isn't on this computer yet"),
        };
        for kind in wanted {
            let path = format!("/api/e2e/records?kind={kind}");
            let Some(v) = get(&path)? else { continue };
            let Some(c) = v["record"]["ciphertext"].as_str() else { continue };
            if let Some(value) = crate::e2e::open_record(&key, &user.id, kind, c).ok().and_then(|o| o["value"].as_str().map(str::to_string)) {
                secrets.insert(kind.clone(), value);
            }
        }
    }
    Ok(Some(apply(d, &values, &secrets, url)))
}

// ───────────────────────────── For the AI ─────────────────────────────

/// The address of the one settings page for `id`.
pub fn page(id: &str) -> String {
    format!("https://accounts.projord.com/account/settings/{id}") // gate: a link the user opens, not a call
}

/// What the AI is told about `id`'s settings: each with its value, choices and default; a secret
/// only as set or not, never its value.
pub fn describe(id: &str, d: &Declared, values: &Map<String, Value>, set: &[String]) -> String {
    let mut lines = vec![];
    for s in &d.settings {
        let line = if s.secret {
            let on = s.sealed_as.as_ref().is_some_and(|k| set.contains(k));
            format!("- {} ({}): secret, {}. Only the user sets it, on {}.", s.name, s.key, if on { "set" } else { "not set" }, page(id))
        } else {
            let now = s.stored_as.as_ref().and_then(|k| values.get(k)).and_then(|v| v.get("value")).cloned().unwrap_or_else(|| s.default.clone());
            let choices = if s.choices.is_empty() { String::new() } else { format!("; one of {}", s.choices.iter().map(|c| format!("{} ({})", c.value, c.name)).collect::<Vec<_>>().join(", ")) };
            format!("- {} ({}): {} is {now}; default {}{choices}.", s.name, s.key, s.kind, s.default)
        };
        lines.push(line);
    }
    let mut out = format!("{}'s settings, kept in the user's Projord account:\n{}", d.name, lines.join("\n"));
    if let Some(site) = &d.site {
        out.push_str(&format!("\nMore of its settings are on its own site: {site}"));
    }
    if d.settings.is_empty() {
        out = match &d.site {
            Some(site) => format!("{}'s settings are on its own site: {site}", d.name),
            None => format!("{} has no settings.", d.name),
        };
    }
    out
}

/// A value checked against its declaration, as the account keeps it, or why it isn't one.
pub fn check(s: &Setting, v: &Value) -> Result<Value, String> {
    match s.kind.as_str() {
        "on_off" => v.as_bool().map(Value::Bool).ok_or_else(|| "value is true or false".into()),
        "choice" => match v.as_str() {
            Some(x) if s.choices.iter().any(|c| c.value == x) => Ok(json!(x)),
            _ => Err(format!("value is one of {}", s.choices.iter().map(|c| c.value.as_str()).collect::<Vec<_>>().join(", "))),
        },
        "text" => match v.as_str() {
            Some(x) => {
                let t = x.split_whitespace().collect::<Vec<_>>().join(" ");
                if s.max.is_some_and(|m| t.chars().count() > m) {
                    Err(format!("value is up to {} characters", s.max.unwrap_or(0)))
                } else {
                    Ok(json!(t))
                }
            }
            None => Err("value is text".into()),
        },
        k => Err(format!("{k} settings can't be changed here")),
    }
}

/// The `settings` tool: which items have settings, or one item's settings with their values.
pub fn list(connector: Option<&str>) -> Result<String> {
    let all = declarations()?.ok_or_else(|| anyhow!("Settings are kept in the Projord account, and nobody is signed in on this computer."))?;
    let Some(id) = connector.filter(|c| !c.is_empty()) else {
        let mut ids: Vec<String> = all.iter().map(|(id, d)| format!("{id} ({})", d.name)).collect();
        ids.sort();
        return Ok(format!("Apps and connectors with settings: {}.", ids.join(", ")));
    };
    let d = all.get(id).ok_or_else(|| anyhow!("{id} declares no settings."))?;
    let values = get("/api/settings")?.and_then(|v| v["settings"].as_object().cloned()).unwrap_or_default();
    let mut set = vec![];
    for kind in d.settings.iter().filter(|s| s.secret).filter_map(|s| s.sealed_as.as_ref()) {
        if get(&format!("/api/e2e/records?kind={kind}"))?.is_some_and(|v| !v["record"].is_null()) {
            set.push(kind.clone());
        }
    }
    Ok(describe(id, d, &values, &set))
}

/// The `change_setting` tool: changes one in the account. A secret is refused: only the user
/// sets it, on the settings page.
pub fn change(connector: &str, key: &str, value: &Value) -> Result<String> {
    let all = declarations()?.ok_or_else(|| anyhow!("Settings are kept in the Projord account, and nobody is signed in on this computer."))?;
    let d = all.get(connector).ok_or_else(|| anyhow!("{connector} declares no settings."))?;
    let s = d.settings.iter().find(|s| s.key == key).ok_or_else(|| anyhow!("{} has no setting {key}.", d.name))?;
    if s.secret {
        bail!("{} is secret: only the user sets it, on {}. Panoram can open that page if they want.", s.name, page(connector));
    }
    let stored = s.stored_as.as_ref().ok_or_else(|| anyhow!("{} isn't kept in the account.", s.name))?;
    let value = check(s, value).map_err(|e| anyhow!("Not changed: {e}."))?;
    let at = chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Millis, true);
    use crate::account::{api, Method};
    let body = json!({ "value": value, "updated_at": at });
    let path = format!("/api/settings/{stored}");
    let answer = api(Method::Put, &path, Some(&body))
        .unreachable(|e| anyhow!("couldn't reach your Projord account ({e})"))
        .no_message("Your Projord account didn't answer. Try again in a moment.")
        .json()?
        .ok_or_else(|| anyhow!("Nobody is signed in to Projord on this computer."))?;
    if connector == "panoram" {
        crate::account_settings::sync_soon();
    }
    let kept = answer["setting"]["value"].clone();
    Ok(if kept == value { format!("{} is now {kept}, on every computer signed in to this account.", s.name) } else { format!("{} wasn't changed: a newer change made elsewhere keeps it at {kept}.", s.name) })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn declared() -> Declared {
        serde_json::from_value(json!({
            "name": "Acme", "site": null,
            "settings": [
                { "key": "api_key", "stored_as": null, "sealed_as": "settings.acme.api_key", "name": "API key", "type": "text", "secret": true, "default": null, "max": 200, "pass": { "header": "Authorization-Key", "prefix": "Key " } },
                { "key": "region", "stored_as": "acme__region", "sealed_as": null, "name": "Region", "type": "choice", "secret": false, "default": "us", "choices": [{ "value": "us", "name": "US" }, { "value": "eu", "name": "Europe" }], "pass": { "url_variable": "region" } },
                { "key": "beta", "stored_as": "acme__beta", "sealed_as": null, "name": "Beta", "type": "on_off", "secret": false, "default": false, "pass": null }
            ]
        }))
        .unwrap()
    }

    #[test]
    fn passes_values_as_declared() {
        let d = declared();
        let mut values = Map::new();
        values.insert("acme__region".into(), json!({ "value": "eu", "updated_at": "t" }));
        let secrets = HashMap::from([("settings.acme.api_key".to_string(), "sk 1/2".to_string())]);
        let p = apply(&d, &values, &secrets, "https://{region}.acme.example/mcp");
        assert_eq!(p.url, "https://eu.acme.example/mcp");
        assert_eq!(p.headers, vec![("Authorization-Key".to_string(), "Key sk 1/2".to_string())]);
    }

    #[test]
    fn defaults_fill_in_and_a_missing_secret_is_left_out() {
        let p = apply(&declared(), &Map::new(), &HashMap::new(), "https://{region}.acme.example/mcp");
        assert_eq!(p.url, "https://us.acme.example/mcp");
        assert!(p.headers.is_empty());
    }

    #[test]
    fn the_ai_never_sees_a_secret() {
        let d = declared();
        let text = describe("acme", &d, &Map::new(), &["settings.acme.api_key".to_string()]);
        assert!(text.contains("API key (api_key): secret, set"));
        assert!(text.contains("Region (region): choice is \"us\""));
        assert!(!text.contains("sk "));
    }

    #[test]
    fn checks_values_by_type() {
        let d = declared();
        assert_eq!(check(&d.settings[1], &json!("eu")), Ok(json!("eu")));
        assert!(check(&d.settings[1], &json!("mars")).is_err());
        assert_eq!(check(&d.settings[2], &json!(true)), Ok(json!(true)));
        assert!(check(&d.settings[2], &json!("on")).is_err());
        assert_eq!(check(&d.settings[0], &json!("  a   b ")), Ok(json!("a b")));
        assert!(check(&d.settings[0], &json!("x".repeat(201))).is_err());
    }

    #[test]
    fn reads_the_accounts_declarations() {
        // The shape GET /api/connectors/settings answers (projord-accounts shared/connector-settings.js).
        let v = json!({ "notion": { "name": "Notion", "site": "https://www.notion.so/profile/integrations", "settings": [] } });
        let d: HashMap<String, Declared> = serde_json::from_value(v).unwrap();
        assert_eq!(describe("notion", &d["notion"], &Map::new(), &[]), "Notion's settings are on its own site: https://www.notion.so/profile/integrations");
    }
}

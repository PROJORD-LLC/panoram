//! Raw HTTP access to the three providers, plus a simple text-in/text-out call used by the router.

use crate::config::{Provider, RunSettings};
use anyhow::{anyhow, bail, Result};
use serde_json::{json, Value};
use std::time::Duration;

pub const ANTHROPIC_URL: &str = "https://api.anthropic.com/v1/messages";
pub const ANTHROPIC_VERSION: &str = "2026-10-21";
pub const OPENAI_URL: &str = "https://api.openai.com/v1/responses";

pub fn gemini_url(model: &str) -> String {
    format!("https://generativelanguage.googleapis.com/v1beta/models/{model}:generateContent")
}

/// Where a Gemini request goes, and its headers: Google with the person's key, or Projord's
/// relay with their Projord sign-in (projord.rs). The body and the answer are the same either way.
pub fn gemini_endpoint(s: &RunSettings, model: &str) -> Result<(String, Vec<(String, String)>)> {
    if s.projord {
        return crate::projord::relay(Provider::Gemini, model);
    }
    Ok((gemini_url(model), vec![("x-goog-api-key".into(), s.api_key.clone()), ("content-type".into(), "application/json".into())]))
}

/// Where a Claude request goes, and its headers: Anthropic with the person's key, or Projord's
/// relay with their Projord sign-in.
pub fn anthropic_endpoint(s: &RunSettings, beta: Option<&str>) -> Result<(String, Vec<(String, String)>)> {
    if s.projord {
        let (url, mut h) = crate::projord::relay(Provider::Anthropic, &s.agent_model)?;
        h.push(("anthropic-version".into(), ANTHROPIC_VERSION.into()));
        if let Some(b) = beta {
            h.push(("anthropic-beta".into(), b.into()));
        }
        return Ok((url, h));
    }
    Ok((ANTHROPIC_URL.to_string(), anthropic_headers(&s.api_key, beta).into_iter().map(|(k, v)| (k.to_string(), v.to_string())).collect()))
}

/// Where an OpenAI request goes, and its headers: OpenAI with the person's key, or Projord's
/// relay with their Projord sign-in.
pub fn openai_endpoint(s: &RunSettings) -> Result<(String, Vec<(String, String)>)> {
    if s.projord {
        return crate::projord::relay(Provider::OpenAI, &s.agent_model);
    }
    Ok((
        OPENAI_URL.to_string(),
        vec![("authorization".into(), format!("Bearer {}", s.api_key)), ("content-type".into(), "application/json".into())],
    ))
}

/// Header pairs as the borrowed slices [`post_json`] takes.
pub fn refs(h: &[(String, String)]) -> Vec<(&str, &str)> {
    h.iter().map(|(k, v)| (k.as_str(), v.as_str())).collect()
}

/// POSTs a Gemini request (see [`gemini_endpoint`]). Through Projord, a sign-in the relay refuses
/// (it ran out early, or the session changed) is refreshed and the request sent once more.
pub fn post_gemini(s: &RunSettings, model: &str, body: &Value) -> Result<Value> {
    let send = || -> Result<Value> {
        let (url, h) = gemini_endpoint(s, model)?;
        let refs: Vec<(&str, &str)> = h.iter().map(|(k, v)| (k.as_str(), v.as_str())).collect();
        post_json(&url, &refs, body)
    };
    match send() {
        Err(e) if s.projord && e.to_string().starts_with("HTTP 401") => {
            crate::account::drop_access_token();
            send()
        }
        r => r,
    }
}

/// One shared HTTP client for the whole app. It keeps finished connections open, so later
/// requests skip the DNS lookup and TLS handshake (~100-300 ms each).
pub(crate) fn agent() -> &'static ureq::Agent {
    static AGENT: std::sync::OnceLock<ureq::Agent> = std::sync::OnceLock::new();
    AGENT.get_or_init(|| {
        let cfg = ureq::Agent::config_builder()
            .http_status_as_error(false)
            .timeout_global(Some(Duration::from_secs(240)))
            .max_idle_age(Duration::from_secs(120))
            .build();
        ureq::Agent::new_with_config(cfg)
    })
}

/// Open (or refresh) a connection to the provider in the background, so the next real request
/// doesn't pay for the handshake. `set_endpoint` is called when Panoram starts; `warm_up` runs
/// then and whenever you start talking (at most every 20 s).
pub fn set_endpoint(url: &str) {
    if let Ok(mut e) = ENDPOINT.lock() {
        *e = url.to_string();
    }
    LAST_WARM.store(0, std::sync::atomic::Ordering::Relaxed);
    warm_up();
}

static ENDPOINT: std::sync::Mutex<String> = std::sync::Mutex::new(String::new());
static LAST_WARM: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

pub fn warm_up() {
    use std::sync::atomic::Ordering;
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    if now.saturating_sub(LAST_WARM.load(Ordering::Relaxed)) < 20 {
        return;
    }
    LAST_WARM.store(now, Ordering::Relaxed);
    let url = ENDPOINT.lock().map(|e| e.clone()).unwrap_or_default();
    if url.is_empty() {
        return;
    }
    std::thread::spawn(move || {
        // An unauthenticated GET is free: it just returns an error status over a fresh connection.
        if let Ok(mut r) = agent().get(&url).call() {
            let _ = r.body_mut().read_to_string();
        }
    });
}

/// POST a JSON body and return the parsed JSON response. Retries rate limits, overloads and
/// server errors a few times with backoff; any other non-2xx status becomes an error that
/// includes the start of the response body.
pub fn post_json(url: &str, headers: &[(&str, &str)], body: &Value) -> Result<Value> {
    // Safeguard: no request to an AI service before the terms are agreed (agreement.rs), and none
    // to a server on this computer the person hasn't said yes to (local_trust.rs).
    crate::agreement::require()?;
    crate::local_trust::require(url)?;
    let agent = agent();
    let mut delay = Duration::from_millis(800);
    let relay = crate::projord::is_relay(url);
    // A task step through the relay that hangs moves to another company instead of waiting.
    let deadline = relay.then(crate::projord::step_deadline).flatten();
    for attempt in 0..4 {
        let mut req = agent.post(url);
        for (k, v) in headers {
            req = req.header(*k, *v);
        }
        if let Some(d) = deadline {
            req = req.config().timeout_recv_response(Some(d)).build();
        }
        let result = req.send_json(body);
        let mut resp = match result {
            Ok(r) => r,
            Err(e) if deadline.is_some() && matches!(e, ureq::Error::Timeout(_)) => {
                return Err(anyhow!("no answer within {}s: {e}", deadline.unwrap_or_default().as_secs()));
            }
            Err(e) if attempt < 3 => {
                crate::orb::online(false);
                crate::orb::retrying();
                std::thread::sleep(delay);
                delay *= 2;
                let _ = e;
                continue;
            }
            Err(e) => {
                crate::orb::online(false);
                return Err(anyhow!("network error: {e}"));
            }
        };
        crate::orb::online(true);
        let status = resp.status().as_u16();
        // Projord's route names which of its models answered (projord.rs `answered`).
        let answered = if relay { resp.headers().get("x-projord-model").and_then(|v| v.to_str().ok()).map(str::to_string) } else { None };
        if relay && status == 401 {
            // The sign-in was refused: the next request refreshes it.
            crate::account::drop_access_token();
        }
        {
            let header = |name: &str| resp.headers().get(name).and_then(|v| v.to_str().ok()).map(str::to_string);
            if relay {
                crate::projord::read_headers(header("x-projord-usage-left").as_deref(), header("x-projord-usage-resets").as_deref());
            } else {
                // The user's own key: a service's rate-limit count shows on the ring (part P).
                crate::orb::read_rate_limits(&header);
            }
        }
        let text = resp
            .body_mut()
            .with_config()
            .limit(64 * 1024 * 1024)
            .read_to_string()
            .unwrap_or_default();
        if (200..300).contains(&status) {
            let mut v: Value = serde_json::from_str(&text).map_err(|e| anyhow!("bad JSON from API: {e}"))?;
            if let (Some(m), true) = (answered, v.is_object()) {
                v["model"] = Value::String(m);
            }
            crate::usage::record(&v);
            return Ok(v);
        }
        // Projord's relay: updated terms to agree to first, for every model.
        if relay && status == 403 && crate::account::note_agreement_body(&text) {
            return Err(crate::account::NeedsAgreement.into());
        }
        // Projord's relay: out of usage isn't retried.
        if relay && status == 429 {
            if let Some(out) = crate::projord::out_of_usage(&text) {
                return Err(out.into());
            }
        }
        let retryable = status == 429 || status == 529 || status >= 500;
        // Through Projord's relay, one retry: after that, Projord's AI moves the request to
        // another company's model (projord.rs `failover`) rather than wait.
        if retryable && attempt < if relay { 1 } else { 3 } {
            crate::orb::retrying();
            std::thread::sleep(delay);
            delay *= 2;
            continue;
        }
        let snippet: String = text.chars().take(700).collect();
        bail!("HTTP {status}: {snippet}");
    }
    bail!("request failed after retries")
}

pub fn anthropic_headers<'a>(key: &'a str, beta: Option<&'a str>) -> Vec<(&'a str, &'a str)> {
    let mut h = vec![
        ("x-api-key", key),
        ("anthropic-version", ANTHROPIC_VERSION),
        ("content-type", "application/json"),
    ];
    if let Some(b) = beta {
        h.push(("anthropic-beta", b));
    }
    h
}

/// The Chat Completions address of a service that speaks the OpenAI format.
pub fn chat_url(base_url: &str) -> String {
    format!("{}/chat/completions", base_url.trim_end_matches('/'))
}

/// Whether an address is on this computer (a local model server).
pub fn is_local(url: &str) -> bool {
    let rest = url.split("://").nth(1).unwrap_or(url);
    let authority = rest.split('/').next().unwrap_or("");
    let host = if authority.starts_with('[') {
        authority.split(']').next().map(|h| &h[1..]).unwrap_or("")
    } else {
        authority.split(':').next().unwrap_or("")
    };
    host.eq_ignore_ascii_case("localhost") || host.starts_with("127.") || host == "::1"
}

/// Headers for a service that speaks the OpenAI format. A server Panoram started on this
/// computer gets the key Panoram gave it (local_trust.rs); OpenRouter is told which app is
/// calling (its public app rankings: the name only, nothing about the user).
pub fn compat_headers(s: &RunSettings) -> Vec<(String, String)> {
    let mut h = vec![("content-type".to_string(), "application/json".to_string())];
    if !s.api_key.is_empty() {
        h.push(("authorization".into(), format!("Bearer {}", s.api_key)));
    } else if let Some(k) = crate::local_trust::key_for(&s.base_url) {
        h.push(("authorization".into(), format!("Bearer {k}")));
    }
    if s.provider == Provider::OpenRouter {
        h.push(("http-referer".into(), "https://www.projord.com/panoram".into()));
        h.push(("x-title".into(), "Panoram".into()));
    }
    h
}

/// Where a request in the OpenAI format goes, and its headers: the service's address (see
/// [`compat_headers`]), or for Projord's own model, Projord's relay with the Projord sign-in.
pub fn compat_endpoint(s: &RunSettings) -> Result<(String, Vec<(String, String)>)> {
    if s.projord {
        return crate::projord::relay(s.provider, &s.agent_model);
    }
    Ok((chat_url(&s.base_url), compat_headers(s)))
}

/// POST to a service that speaks the OpenAI format (see [`compat_endpoint`]). Through Projord, a
/// sign-in the relay refuses is refreshed and the request sent once more, as for Gemini.
pub fn post_compat(s: &RunSettings, body: &Value) -> Result<Value> {
    let send = || -> Result<Value> {
        let (url, h) = compat_endpoint(s)?;
        post_json(&url, &refs(&h), body)
    };
    let v = match send() {
        Err(e) if s.projord && e.to_string().starts_with("HTTP 401") => {
            crate::account::drop_access_token();
            send()
        }
        r => r,
    };
    if v.is_ok() && s.provider == Provider::OpenRouter && !s.projord {
        openrouter_credit(&s.api_key);
    }
    v
}

/// OpenRouter's credit left on the user's own key, for the usage ring (part P): asked of
/// OpenRouter itself (its `/key` page, with the same key), at most every five minutes. A key with
/// no credit limit shows no ring.
fn openrouter_credit(key: &str) {
    static LAST: std::sync::Mutex<Option<std::time::Instant>> = std::sync::Mutex::new(None);
    {
        let Ok(mut last) = LAST.lock() else { return };
        if last.is_some_and(|l| l.elapsed() < Duration::from_secs(300)) || key.is_empty() {
            return;
        }
        *last = Some(std::time::Instant::now());
    }
    let auth = format!("Bearer {key}");
    let _ = std::thread::Builder::new().name("openrouter-credit".into()).spawn(move || {
        let Ok(mut r) = agent().get("https://openrouter.ai/api/v1/key").header("authorization", &auth).call() else { return };
        let v: Value = r.body_mut().read_json().unwrap_or_default();
        if let Some(left) = openrouter_left(&v) {
            crate::orb::key_usage(left, Duration::from_secs(3600));
        }
    });
}

/// What's left of an OpenRouter key's credit limit, from its `/key` page.
fn openrouter_left(v: &Value) -> Option<f32> {
    let d = &v["data"];
    let (left, limit) = (d["limit_remaining"].as_f64()?, d["limit"].as_f64()?);
    (limit > 0.0).then(|| (left / limit).clamp(0.0, 1.0) as f32)
}

/// Settings a request to a local server adds: no thinking before answering (local models think
/// slowly, and the router's answer is short).
pub fn local_extras(s: &RunSettings, body: &mut Value) {
    // Projord's own model is a open-model model too, served the same way (vLLM takes the same setting).
    if matches!(s.provider, Provider::Local | Provider::Projord) {
        body["chat_template_kwargs"] = json!({ "enable_thinking": false });
    }
    // Projord's server decides which of its models answers (projord.rs `OWN_MODEL`); this says
    // how hard the request is and where its task stands.
    if s.provider == Provider::Projord {
        body["projord"] = crate::projord::hint().json();
    }
}

/// A simple request (understanding what was said, a short line): on Projord's AI, the model on
/// this computer when one is installed, stepping up to the relay if it fails; otherwise
/// [`complete_text`] with the router model.
pub fn complete_simple(s: &RunSettings, system: &str, user: &str) -> Result<String> {
    // Their own AI first; Projord's behind it when they're signed in (projord.rs `own_first`).
    crate::projord::own_first(s, |c| complete_simple_on(c, system, user))
}

thread_local! {
    /// Who answered this thread's last [`complete_simple`] (crate::actor's names).
    static SIMPLE_BY: std::cell::RefCell<Option<String>> = const { std::cell::RefCell::new(None) };
}

/// The actor (crate::actor) whose model answered this thread's last [`complete_simple`]: what the
/// Training Program records as having decided what a sentence was (tester/said.rs).
pub fn simple_answered_by() -> Option<String> {
    SIMPLE_BY.with(|b| b.borrow().clone())
}

fn answered_by(s: &RunSettings, model: &str) {
    let actor = crate::actor::for_model(s.provider, model);
    SIMPLE_BY.with(|b| *b.borrow_mut() = Some(actor));
}

fn complete_simple_on(s: &RunSettings, system: &str, user: &str) -> Result<String> {
    SIMPLE_BY.with(|b| *b.borrow_mut() = None);
    if let Some(local) = &s.simple_local {
        match complete_text(local, &local.router_model, system, user) {
            Ok(t) if !t.trim().is_empty() => {
                answered_by(local, &local.router_model);
                return Ok(t);
            }
            Ok(_) => crate::logs::append("projord", "the local model answered nothing; stepping up"),
            Err(e) => crate::logs::append("projord", &format!("the local model failed ({e:#}); stepping up")),
        }
    }
    if s.projord {
        use crate::projord::{chain, first_word_wait, race, Level};
        let (system, user) = (system.to_string(), user.to_string());
        let ask = std::sync::Arc::new(move |c: &crate::config::RunSettings| complete_text(c, &c.router_model, &system, &user));
        let routes = chain(Level::Simple);
        let (i, t) = race(&routes, first_word_wait(Level::Simple), ask)?;
        if let Some(c) = routes.get(i) {
            answered_by(c, &c.router_model);
        }
        return Ok(t);
    }
    let t = complete_text(s, &s.router_model, system, user)?;
    answered_by(s, &s.router_model);
    Ok(t)
}

/// One-shot text completion with the given model. Used by the Tier 2 intent router.
pub fn complete_text(s: &RunSettings, model: &str, system: &str, user: &str) -> Result<String> {
    complete_text_usage(s, model, system, user).map(|(t, _)| t)
}

/// [`complete_text`], plus the service's token counts (for the router check).
///
/// No thinking before answering: the router's answer is a short label, it runs on everything the
/// microphone hears, and thinking is billed and makes the wait vary from one sentence to the
/// next. Claude: thinking off (allowed at low effort). ChatGPT: reasoning "none" (its default is
/// medium). Gemini: thinking level "minimal", its lowest; it has no off. PANORAM_ROUTER_THINK=1
/// sends the requests as before, for comparisons.
pub fn complete_text_usage(s: &RunSettings, model: &str, system: &str, user: &str) -> Result<(String, Value)> {
    let think = std::env::var_os("PANORAM_ROUTER_THINK").is_some();
    if s.provider.is_compatible() {
        let mut body = json!({
            "model": model,
            "max_tokens": 1024,
            "messages": [
                { "role": "system", "content": system },
                { "role": "user", "content": user },
            ],
        });
        local_extras(s, &mut body);
        let v = post_compat(s, &body)?;
        return Ok((chat_text(&v), v["usage"].clone()));
    }
    match s.provider {
        Provider::OpenRouter | Provider::Local | Provider::Projord => unreachable!("handled above"),
        Provider::Anthropic => {
            let mut body = json!({
                "model": model,
                "max_tokens": 1024,
                "system": system,
                "output_config": { "effort": "low" },
                "messages": [{ "role": "user", "content": user }],
            });
            if !think {
                body["thinking"] = json!({ "type": "disabled" });
            }
            let (url, h) = anthropic_endpoint(s, None)?;
            let v = post_lean(&LEAN_REFUSED[0], "thinking", &url, &refs(&h), body)?;
            Ok((anthropic_text(&v), v["usage"].clone()))
        }
        Provider::OpenAI => {
            let mut body = json!({ "model": model, "instructions": system, "input": user });
            if !think {
                body["reasoning"] = json!({ "effort": "none" });
            }
            let (url, h) = openai_endpoint(s)?;
            let v = post_lean(&LEAN_REFUSED[1], "reasoning", &url, &refs(&h), body)?;
            Ok((openai_text(&v), v["usage"].clone()))
        }
        Provider::Gemini => {
            let mut body = json!({
                "systemInstruction": { "parts": [{ "text": system }] },
                "contents": [{ "role": "user", "parts": [{ "text": user }] }],
            });
            if !think {
                body["generationConfig"] = json!({ "thinkingConfig": { "thinkingLevel": "minimal" } });
            }
            let (url, h) = gemini_endpoint(s, model)?;
            let refs: Vec<(&str, &str)> = h.iter().map(|(k, v)| (k.as_str(), v.as_str())).collect();
            let v = match post_lean(&LEAN_REFUSED[2], "generationConfig", &url, &refs, body.clone()) {
                // Through Projord, a refused sign-in is refreshed once.
                Err(e) if s.projord && e.to_string().starts_with("HTTP 401") => {
                    crate::account::drop_access_token();
                    let (url, h) = gemini_endpoint(s, model)?;
                    let refs: Vec<(&str, &str)> = h.iter().map(|(k, v)| (k.as_str(), v.as_str())).collect();
                    post_lean(&LEAN_REFUSED[2], "generationConfig", &url, &refs, body)?
                }
                r => r?,
            };
            Ok((gemini_text(&v), v["usageMetadata"].clone()))
        }
    }
}

/// Set once a service refused the router's no-thinking setting (Claude, ChatGPT, Gemini).
static LEAN_REFUSED: [std::sync::atomic::AtomicBool; 3] = [
    std::sync::atomic::AtomicBool::new(false),
    std::sync::atomic::AtomicBool::new(false),
    std::sync::atomic::AtomicBool::new(false),
];

/// POSTs the router's request. If the service refuses the no-thinking field (`field`) as a bad
/// request, for example after a model change, sends it again without that field and leaves it
/// out from then on, so the router keeps working with the model's own default.
fn post_lean(refused: &std::sync::atomic::AtomicBool, field: &str, url: &str, headers: &[(&str, &str)], mut body: Value) -> Result<Value> {
    use std::sync::atomic::Ordering;
    if refused.load(Ordering::Relaxed) {
        if let Some(o) = body.as_object_mut() {
            o.remove(field);
        }
    }
    match post_json(url, headers, &body) {
        Err(e) if body.get(field).is_some() && e.to_string().starts_with("HTTP 400") => {
            eprintln!("router: the service refused its no-thinking setting; using its default ({e:#})");
            refused.store(true, Ordering::Relaxed);
            if let Some(o) = body.as_object_mut() {
                o.remove(field);
            }
            post_json(url, headers, &body)
        }
        r => r,
    }
}

pub fn anthropic_text(v: &Value) -> String {
    v["content"]
        .as_array()
        .map(|blocks| {
            blocks
                .iter()
                .filter(|b| b["type"] == "text")
                .filter_map(|b| b["text"].as_str())
                .collect::<Vec<_>>()
                .join("")
        })
        .unwrap_or_default()
}

pub fn openai_text(v: &Value) -> String {
    let mut out = String::new();
    for item in v["output"].as_array().into_iter().flatten() {
        if item["type"] == "message" {
            for c in item["content"].as_array().into_iter().flatten() {
                if c["type"] == "output_text" {
                    out.push_str(c["text"].as_str().unwrap_or(""));
                }
            }
        }
    }
    out
}

/// The text of a Chat Completions reply. Content is a string, or (some servers) a list of parts.
pub fn chat_text(v: &Value) -> String {
    let c = &v["choices"][0]["message"]["content"];
    match c {
        Value::String(s) => s.clone(),
        Value::Array(parts) => parts
            .iter()
            .filter(|p| p["type"] == "text")
            .filter_map(|p| p["text"].as_str())
            .collect::<Vec<_>>()
            .join(""),
        _ => String::new(),
    }
}

pub fn gemini_text(v: &Value) -> String {
    v["candidates"][0]["content"]["parts"]
        .as_array()
        .map(|parts| {
            parts
                .iter()
                .filter(|p| p["thought"] != true)
                .filter_map(|p| p["text"].as_str())
                .collect::<Vec<_>>()
                .join("")
        })
        .unwrap_or_default()
}

/// Pull the first {...} object out of a model reply (tolerates code fences and chatter).
pub fn extract_json_object(s: &str) -> Option<Value> {
    let start = s.find('{')?;
    let end = s.rfind('}')?;
    if end <= start {
        return None;
    }
    serde_json::from_str(&s[start..=end]).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn openrouter_credit_left() {
        assert_eq!(openrouter_left(&json!({"data": {"limit": 20.0, "limit_remaining": 5.0}})), Some(0.25));
        assert_eq!(openrouter_left(&json!({"data": {"limit": null, "limit_remaining": null}})), None);
        assert_eq!(openrouter_left(&json!({"data": {"limit": 0.0, "limit_remaining": 0.0}})), None);
    }

    #[test]
    fn knows_local_addresses() {
        assert!(is_local("http://localhost:11434/v1"));
        assert!(is_local("http://127.0.0.1:8080/v1"));
        assert!(is_local("http://[::1]:1234/v1"));
        assert!(!is_local("https://openrouter.ai/api/v1"));
        assert!(!is_local("http://localhost.evil.com/v1"));
        assert_eq!(chat_url("http://localhost:11434/v1/"), "http://localhost:11434/v1/chat/completions");
    }

    #[test]
    fn projords_own_model_like_a_local_one() {
        let own = crate::projord::settings_for(crate::projord::Route { provider: Provider::Projord, model: crate::projord::OWN_MODEL });
        assert!(own.provider.is_compatible() && !own.provider.needs_key() && own.projord);
        assert!(!Provider::ALL.contains(&Provider::Projord), "never picked in the settings");
        // Answers without thinking first, as a open-model model on this computer does.
        let mut body = json!({ "model": crate::projord::OWN_MODEL });
        local_extras(&own, &mut body);
        assert_eq!(body["chat_template_kwargs"]["enable_thinking"], false);
        // Tells Projord's server how hard the request is, for its choice of model.
        assert_eq!(body["projord"], crate::projord::hint().json());
        // Its own key or address is never used: it goes through the relay.
        assert!(own.api_key.is_empty() && own.base_url.is_empty());
        let mut other = json!({});
        local_extras(&RunSettings { provider: Provider::OpenRouter, ..own }, &mut other);
        assert!(other.get("chat_template_kwargs").is_none() && other.get("projord").is_none());
    }
}

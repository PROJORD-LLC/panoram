//! Raw HTTP access to the three providers, plus a simple text-in/text-out call used by the router.

use crate::config::{Provider, RunSettings};
use anyhow::{anyhow, bail, Result};
use serde_json::{json, Value};
use std::time::Duration;

pub const ANTHROPIC_VERSION: &str = "2026-10-21";

/// Where a Gemini request goes, and its headers: Projord's relay with the Projord sign-in
/// (projord.rs).
pub fn gemini_endpoint(model: &str) -> Result<(String, Vec<(String, String)>)> {
    crate::projord::relay(Provider::Gemini, model)
}

/// Where a Claude request goes, and its headers: Projord's relay with the Projord sign-in.
pub fn anthropic_endpoint(s: &RunSettings, beta: Option<&str>) -> Result<(String, Vec<(String, String)>)> {
    let (url, mut h) = crate::projord::relay(Provider::Anthropic, &s.agent_model)?;
    h.push(("anthropic-version".into(), ANTHROPIC_VERSION.into()));
    if let Some(b) = beta {
        h.push(("anthropic-beta".into(), b.into()));
    }
    Ok((url, h))
}

/// Where an OpenAI request goes, and its headers: Projord's relay with the Projord sign-in.
pub fn openai_endpoint(s: &RunSettings) -> Result<(String, Vec<(String, String)>)> {
    crate::projord::relay(Provider::OpenAI, &s.agent_model)
}

/// Header pairs as the borrowed slices [`post_json`] takes.
pub fn refs(h: &[(String, String)]) -> Vec<(&str, &str)> {
    h.iter().map(|(k, v)| (k.as_str(), v.as_str())).collect()
}

/// Where a one-shot request ([`one_shot`]) for `s`'s service goes, and its headers.
pub fn endpoint(s: &RunSettings, model: &str) -> Result<(String, Vec<(String, String)>)> {
    match s.provider {
        Provider::Projord => compat_endpoint(s),
        Provider::Anthropic => anthropic_endpoint(s, None),
        Provider::OpenAI => openai_endpoint(s),
        Provider::Gemini => gemini_endpoint(model),
    }
}

/// POSTs `body` where `endpoint` says, asking it again for each try. Through Projord, a sign-in
/// the relay refuses (HTTP 401: it ran out early, or the session changed) is refreshed and the
/// request sent once more. Every request to an AI service goes through here.
pub fn post(s: &RunSettings, endpoint: impl Fn() -> Result<(String, Vec<(String, String)>)>, body: &Value) -> Result<Value> {
    let send = || -> Result<Value> {
        let (url, h) = endpoint()?;
        post_json(&url, &refs(&h), body)
    };
    match send() {
        Err(e) if s.projord && e.to_string().starts_with("HTTP 401") => {
            crate::account::drop_access_token();
            send()
        }
        r => r,
    }
}

/// [`post`]. If the service refuses the thinking setting `field` as a bad request (HTTP 400: a
/// model that doesn't take it, for example after a model change), sends the request again
/// without it. With `sticky`, the field is left out from then on, so the next requests don't pay
/// for the refusal. An empty `field` means there's none to leave out.
pub fn post_thinking(
    s: &RunSettings,
    endpoint: impl Fn() -> Result<(String, Vec<(String, String)>)>,
    body: &mut Value,
    field: &str,
    sticky: Option<&std::sync::atomic::AtomicBool>,
) -> Result<Value> {
    use std::sync::atomic::Ordering;
    if sticky.is_some_and(|f| f.load(Ordering::Relaxed)) {
        if let Some(o) = body.as_object_mut() {
            o.remove(field);
        }
    }
    match post(s, &endpoint, body) {
        Err(e) if !field.is_empty() && body.get(field).is_some() && e.to_string().starts_with("HTTP 400") => {
            if let Some(f) = sticky {
                eprintln!("the service refused the thinking setting {field}; using its default ({e:#})");
                f.store(true, Ordering::Relaxed);
            }
            if let Some(o) = body.as_object_mut() {
                o.remove(field);
            }
            post(s, &endpoint, body)
        }
        r => r,
    }
}

/// POSTs a Gemini request (see [`gemini_endpoint`]) with [`post`].
pub fn post_gemini(s: &RunSettings, model: &str, body: &Value) -> Result<Value> {
    post(s, || gemini_endpoint(model), body)
}

/// One shared HTTP client for the whole app. It keeps finished connections open, so later
/// requests skip the DNS lookup and TLS handshake (~100-300 ms each). A status that isn't 2xx is
/// an answer, not an error; requests that want their own time limit use [`timed`].
pub(crate) fn agent() -> &'static ureq::Agent {
    static AGENT: std::sync::OnceLock<ureq::Agent> = std::sync::OnceLock::new();
    AGENT.get_or_init(|| {
        let cfg = ureq::Agent::config_builder()
            .http_status_as_error(false)
            .timeout_global(Some(Duration::from_secs(240)))
            .max_idle_age(Duration::from_secs(120))
            .user_agent(concat!("Panoram/", env!("CARGO_PKG_VERSION")))
            .build();
        ureq::Agent::new_with_config(cfg)
    })
}

/// A request on the shared client ([`agent`]) with its own time limit.
pub(crate) fn timed<B>(req: ureq::RequestBuilder<B>, timeout: Duration) -> ureq::RequestBuilder<B> {
    req.config().timeout_global(Some(timeout)).build()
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
    let now = crate::now::secs().max(0) as u64;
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
    // Safeguard: no request to an AI service before the terms are agreed (agreement.rs).
    crate::agreement::require()?;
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


/// The task check's own server (taskset.rs `--task-check local` or `projord` with
/// PANORAM_TASK_LOCAL or PANORAM_TASK_URL): its address (`.../v1`) and key. Set only by the task
/// check, for projord-ai's checks of its open model; never by setup, settings or requests.
static TASK_CHECK_SERVER: std::sync::Mutex<Option<(String, String)>> = std::sync::Mutex::new(None);

pub fn set_task_check_server(base_url: &str, key: &str) {
    if let Ok(mut s) = TASK_CHECK_SERVER.lock() {
        *s = Some((base_url.trim_end_matches('/').to_string(), key.to_string()));
    }
}

/// Where a request in the OpenAI format (Projord's own model) goes, and its headers: Projord's
/// relay with the Projord sign-in, or in the task check, its own server.
pub fn compat_endpoint(s: &RunSettings) -> Result<(String, Vec<(String, String)>)> {
    if !s.projord {
        if let Some((base, key)) = TASK_CHECK_SERVER.lock().ok().and_then(|t| t.clone()) {
            let mut h = vec![("content-type".to_string(), "application/json".to_string())];
            if !key.is_empty() {
                h.push(("authorization".into(), format!("Bearer {key}")));
            }
            return Ok((format!("{base}/chat/completions"), h));
        }
    }
    crate::projord::relay(s.provider, &s.agent_model)
}

/// POST to a service that speaks the OpenAI format (see [`compat_endpoint`]) with [`post`].
pub fn post_compat(s: &RunSettings, body: &Value) -> Result<Value> {
    post(s, || compat_endpoint(s), body)
}

/// Settings a request to Projord's own model adds: how hard the request is. It answers without
/// thinking first unless asked, so nothing is sent for that.
pub fn local_extras(s: &RunSettings, body: &mut Value) {
    // Projord's server decides which of its models answers (projord.rs `OWN_MODEL`); this says
    // how hard the request is and where its task stands.
    if s.provider == Provider::Projord {
        body["projord"] = crate::projord::hint().json();
    }
}

/// A simple request (understanding what was said, a short line): on Projord's AI, its simple
/// level's models, raced; otherwise [`complete_text`] with the router model.
pub fn complete_simple(s: &RunSettings, system: &str, user: &str) -> Result<String> {
    complete_simple_on(s, system, user)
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
/// No thinking before answering ([`Thinking::Least`]): the router's answer is a short label, it
/// runs on everything the microphone hears, and thinking is billed and makes the wait vary from
/// one sentence to the next. PANORAM_ROUTER_THINK=1 sends the requests as before, for comparisons.
pub fn complete_text_usage(s: &RunSettings, model: &str, system: &str, user: &str) -> Result<(String, Value)> {
    let thinking = if std::env::var_os("PANORAM_ROUTER_THINK").is_some() { Thinking::Default } else { Thinking::Least };
    let (mut body, field) = one_shot(s, model, system, user, 1024, thinking);
    let sticky = match s.provider {
        Provider::Anthropic => Some(&LEAN_REFUSED[0]),
        Provider::OpenAI => Some(&LEAN_REFUSED[1]),
        Provider::Gemini => Some(&LEAN_REFUSED[2]),
        Provider::Projord => None,
    };
    let v = post_thinking(s, || endpoint(s, model), &mut body, field, sticky)?;
    Ok(match s.provider {
        Provider::Projord => (chat_text(&v), v["usage"].clone()),
        Provider::Anthropic => (anthropic_text(&v), v["usage"].clone()),
        Provider::OpenAI => (openai_text(&v), v["usage"].clone()),
        Provider::Gemini => (gemini_text(&v), v["usageMetadata"].clone()),
    })
}

/// Set once a service refused the router's no-thinking setting (Claude, ChatGPT, Gemini).
static LEAN_REFUSED: [std::sync::atomic::AtomicBool; 3] = [
    std::sync::atomic::AtomicBool::new(false),
    std::sync::atomic::AtomicBool::new(false),
    std::sync::atomic::AtomicBool::new(false),
];

/// How much a one-shot request thinks before answering.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Thinking {
    /// The model's own default: nothing is sent for it.
    Default,
    /// The least each service allows. Claude: thinking off (allowed at low effort). ChatGPT:
    /// reasoning "none" (its default is medium). Gemini: thinking level "minimal", its lowest; it
    /// has no off.
    Least,
    /// Low: effort "low" on Claude and ChatGPT, thinking level "low" on Gemini.
    Low,
}

/// A one-shot request (a system text and one user turn) in `s`'s service's format, and the field
/// holding its thinking setting, for [`post_thinking`] ("" when there's none). `max_tokens` is
/// Claude's limit; Projord's own model always gets 1024 and decides its thinking itself.
pub fn one_shot(s: &RunSettings, model: &str, system: &str, user: &str, max_tokens: u32, thinking: Thinking) -> (Value, &'static str) {
    match s.provider {
        Provider::Projord => {
            let mut body = json!({
                "model": model,
                "max_tokens": 1024,
                "messages": [
                    { "role": "system", "content": system },
                    { "role": "user", "content": user },
                ],
            });
            local_extras(s, &mut body);
            (body, "")
        }
        Provider::Anthropic => {
            let mut body = json!({
                "model": model,
                "max_tokens": max_tokens,
                "system": system,
                "output_config": { "effort": "low" },
                "messages": [{ "role": "user", "content": user }],
            });
            match thinking {
                Thinking::Least => {
                    body["thinking"] = json!({ "type": "disabled" });
                    (body, "thinking")
                }
                Thinking::Low => (body, "output_config"),
                Thinking::Default => (body, "thinking"),
            }
        }
        Provider::OpenAI => {
            let mut body = json!({ "model": model, "instructions": system, "input": user });
            match thinking {
                Thinking::Least => body["reasoning"] = json!({ "effort": "none" }),
                Thinking::Low => body["reasoning"] = json!({ "effort": "low" }),
                Thinking::Default => {}
            }
            (body, "reasoning")
        }
        Provider::Gemini => {
            let mut body = json!({
                "systemInstruction": { "parts": [{ "text": system }] },
                "contents": [{ "role": "user", "parts": [{ "text": user }] }],
            });
            match thinking {
                Thinking::Least => body["generationConfig"] = json!({ "thinkingConfig": { "thinkingLevel": "minimal" } }),
                Thinking::Low => body["generationConfig"] = json!({ "thinkingConfig": { "thinkingLevel": "low" } }),
                Thinking::Default => {}
            }
            (body, "generationConfig")
        }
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
    fn projords_own_model_gets_its_hint_only() {
        let own = crate::projord::settings_for(crate::projord::Route { provider: Provider::Projord, model: crate::projord::OWN_MODEL });
        assert!(own.provider.is_compatible() && own.projord);
        // Nothing that only one model family takes: Projord's server turns thinking off itself.
        let mut body = json!({ "model": crate::projord::OWN_MODEL });
        local_extras(&own, &mut body);
        assert!(body.get("chat_template_kwargs").is_none());
        // Tells Projord's server how hard the request is, for its choice of model.
        assert_eq!(body["projord"], crate::projord::hint().json());
        let mut other = json!({});
        local_extras(&RunSettings { provider: Provider::Gemini, ..own }, &mut other);
        assert!(other.get("chat_template_kwargs").is_none() && other.get("projord").is_none());
    }
}

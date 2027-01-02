//! Requests to the AI: Projord's AI through its relay with the Projord sign-in, or the person's own
//! (own_ai.rs); the shared HTTP client, and a simple text-in/text-out call used by the router.

use crate::config::RunSettings;
use anyhow::{anyhow, bail, Result};
use serde_json::{json, Value};
use std::time::Duration;

/// Header pairs as the borrowed slices [`post_json`] takes.
pub fn refs(h: &[(String, String)]) -> Vec<(&str, &str)> {
    h.iter().map(|(k, v)| (k.as_str(), v.as_str())).collect()
}

/// POSTs `body` where `endpoint` says, asking it again for each try. Through Projord, a sign-in
/// the relay refuses (HTTP 401: it ran out early, or the session changed mid-request) is renewed
/// and the request sent once more, as account.rs `api` does. Every request to an AI service goes
/// through here.
pub fn post(s: &RunSettings, endpoint: impl Fn() -> Result<(String, Vec<(String, String)>)>, body: &Value) -> Result<Value> {
    // Before the terms are agreed, not even the key is read (agreement.rs).
    crate::agreement::require()?;
    let prepared = s.own.as_ref().map(|o| crate::own_ai::prepare(o, body));
    let body = prepared.as_ref().unwrap_or(body);
    renewing(&endpoint, |url, h| post_json(url, &refs(h), body), crate::account::drop_access_token)
}

/// Sends once. When Projord's relay refuses the sign-in, `drop_sign_in` drops it and the endpoint
/// is asked again, which renews it (account.rs `access_token`), and the request goes once more
/// with the new one. Any other answer, and a second refusal, is the result.
fn renewing(
    endpoint: &dyn Fn() -> Result<(String, Vec<(String, String)>)>,
    send: impl Fn(&str, &[(String, String)]) -> Result<Value>,
    drop_sign_in: impl Fn(),
) -> Result<Value> {
    let (url, h) = endpoint()?;
    match send(&url, &h) {
        Err(e) if crate::projord::is_relay(&url) && e.to_string().starts_with("HTTP 401") => {
            drop_sign_in();
            let (url, h) = endpoint()?;
            send(&url, &h)
        }
        r => r,
    }
}

/// One shared HTTP client for the whole app. It keeps finished connections open, so later
/// requests skip the DNS lookup and TLS handshake (~100-300 ms each). A status that isn't 2xx is
/// an answer, not an error; requests that want their own time limit use [`timed`].
pub(crate) fn agent() -> &'static ureq::Agent {
    static AGENT: std::sync::OnceLock<ureq::Agent> = std::sync::OnceLock::new();
    AGENT.get_or_init(|| {
        let cfg = crate::net::builder()
            .http_status_as_error(false)
            .timeout_global(Some(Duration::from_secs(240)))
            .max_idle_age(Duration::from_secs(120))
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
    let relay = crate::projord::is_relay(url);
    // A task step through the relay that hangs is asked again from the screen instead of waiting.
    let deadline = relay.then(crate::projord::step_deadline).flatten();
    // What this computer handled with no request since the last one rides along (projord/local.rs);
    // a request that fails gives the counts back.
    let local = relay.then(crate::projord::take_local).flatten();
    let local_value = local.as_ref().map(|l| l.value());
    // The open conversation rides in the hints, so Projord's server keeps its card up (route.rs).
    let marked = crate::projord::with_conversation(url, body);
    let body = marked.as_ref().unwrap_or(body);
    let result = send_tries(agent, url, headers, body, relay, deadline, local_value.as_deref());
    if let (Some(l), false) = (local, result.is_ok()) {
        l.put_back();
    }
    result
}

/// [`post_json`]'s tries.
fn send_tries(agent: &ureq::Agent, url: &str, headers: &[(&str, &str)], body: &Value, relay: bool, deadline: Option<Duration>, local: Option<&str>) -> Result<Value> {
    let mut delay = Duration::from_millis(800);
    // The exact bytes sent, which a Projord session key's proof covers (session_key.rs).
    let bytes = serde_json::to_vec(body)?;
    let typed = headers.iter().any(|(k, _)| k.eq_ignore_ascii_case("content-type"));
    for attempt in 0..4 {
        let mut req = agent.post(url);
        for (k, v) in headers {
            req = req.header(*k, *v);
        }
        if !typed {
            req = req.header("content-type", "application/json");
        }
        // A new proof each try: each carries its own time and nonce.
        if let Some(p) = crate::session_key::proof_for("POST", url, headers, &bytes) {
            req = req.header(crate::session_key::HEADER, p);
        }
        if let Some(v) = local {
            req = req.header(crate::projord::LocalCounts::HEADER, v);
        }
        if let Some(d) = deadline {
            req = req.config().timeout_recv_response(Some(d)).build();
        }
        let result = req.send(&bytes[..]);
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
                crate::projord::note_answer();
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
        if retryable && attempt < 3 {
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

/// Whether a request with these settings goes to Projord's relay (where [`endpoint`] sends it),
/// which leaves sampling to Projord's server: the task check's fixed temperature goes only to its
/// own server or the person's own AI.
pub fn goes_to_relay(s: &RunSettings) -> bool {
    s.own.is_none() && (s.projord || TASK_CHECK_SERVER.lock().ok().is_none_or(|t| t.is_none()))
}

/// Where a request goes, and its headers: the person's own AI (own_ai.rs), Projord's relay with
/// the Projord sign-in, or in the task check, its own server.
pub fn endpoint(s: &RunSettings) -> Result<(String, Vec<(String, String)>)> {
    if let Some(own) = &s.own {
        return crate::own_ai::endpoint(own);
    }
    if !s.projord {
        if let Some((base, key)) = TASK_CHECK_SERVER.lock().ok().and_then(|t| t.clone()) {
            let mut h = vec![("content-type".to_string(), "application/json".to_string())];
            if !key.is_empty() {
                h.push(("authorization".into(), format!("Bearer {key}")));
            }
            return Ok((format!("{base}/chat/completions"), h));
        }
    }
    crate::projord::relay()
}

/// POSTs a request (see [`endpoint`]) with [`post`].
pub fn post_ai(s: &RunSettings, body: &Value) -> Result<Value> {
    post(s, || endpoint(s), body)
}

/// What a request tells Projord's server, for its choice of which of its models answers: how hard
/// the request is and where its task stands (projord/route.rs `Hint`). Its models answer without
/// thinking first unless asked, so nothing is sent for that.
pub fn projord_hint(body: &mut Value) {
    body["projord"] = crate::projord::hint().json();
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

/// Sets this thread's [`simple_answered_by`]: the answer came from a request made on another thread.
pub fn set_simple_answered_by(by: Option<String>) {
    SIMPLE_BY.with(|b| *b.borrow_mut() = by);
}

/// A simple request (understanding what was said, a short line) on the AI in use.
pub fn complete_simple(s: &RunSettings, system: &str, user: &str) -> Result<String> {
    SIMPLE_BY.with(|b| *b.borrow_mut() = None);
    let (t, v) = complete_text_reply(s, system, user)?;
    let by = match crate::projord::answered(&v) {
        Some(model) if s.projord => crate::actor::for_model(&model),
        _ => crate::actor::for_settings(s),
    };
    SIMPLE_BY.with(|b| *b.borrow_mut() = Some(by));
    Ok(t)
}

/// One-shot text completion, with the whole reply (its token counts, for the router check, and
/// the model that answered).
pub fn complete_text_reply(s: &RunSettings, system: &str, user: &str) -> Result<(String, Value)> {
    let v = post_ai(s, &one_shot(&s.model, system, user))?;
    Ok((chat_text(&v), v))
}

/// A one-shot request: a system text and one user turn.
pub fn one_shot(model: &str, system: &str, user: &str) -> Value {
    let mut body = json!({
        "model": model,
        "max_tokens": 1024,
        "messages": [
            { "role": "system", "content": system },
            { "role": "user", "content": user },
        ],
    });
    projord_hint(&mut body);
    body
}

/// The model's reasoning markers. A reply is never shown or said with them in it.
pub const THINK_TAGS: [&str; 2] = ["<think>", "</think>"];

/// A reply without the model's reasoning: what follows the last `</think>` (reasoning written
/// without its opening tag ends there; owner's log, Dec 30, 2026, a second answer after one),
/// with any other reasoning marker taken out.
pub fn without_reasoning(text: &str) -> String {
    let after = text.rfind(THINK_TAGS[1]).map_or(text, |i| &text[i + THINK_TAGS[1].len()..]);
    let mut out = after.to_string();
    for t in THINK_TAGS {
        out = out.replace(t, "");
    }
    if out.len() == text.len() {
        out
    } else {
        out.trim_start().to_string()
    }
}

/// The text of a Chat Completions reply, without the model's reasoning. Content is a string, or
/// (some servers) a list of parts.
pub fn chat_text(v: &Value) -> String {
    without_reasoning(&raw_chat_text(v))
}

fn raw_chat_text(v: &Value) -> String {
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

    /// The owner's reply of Dec 30, 2026: an answer, "</think>", then the answer again. Only the
    /// last is the reply, and no marker is left anywhere.
    #[test]
    fn reasoning_never_reaches_the_reply() {
        assert_eq!(without_reasoning("First go.\n</think>\n\nThe answer."), "The answer.");
        assert_eq!(without_reasoning("<think>hmm</think>Yes."), "Yes.");
        assert_eq!(without_reasoning("Plain <think> text."), "Plain  text.");
        assert_eq!(without_reasoning("  Untouched."), "  Untouched.");
        let v = json!({ "choices": [{ "message": { "content": "a</think>b" } }] });
        assert_eq!(chat_text(&v), "b");
    }

    /// The owner's question that failed when the session changed mid-question (Dec 28, 2026):
    /// Projord's relay refused the sign-in once, and the request is sent again with a renewed one,
    /// once. Another service's 401 isn't Projord's sign-in, and isn't sent again.
    #[test]
    fn a_refused_sign_in_is_renewed_once() {
        use std::cell::{Cell, RefCell};
        let relay = crate::projord::relay_url();
        let token = Cell::new(1);
        let sent: RefCell<Vec<String>> = RefCell::new(vec![]);
        let endpoint = || Ok((relay.clone(), vec![("authorization".to_string(), format!("Bearer t{}", token.get()))]));
        let send = |_: &str, h: &[(String, String)]| -> Result<Value> {
            sent.borrow_mut().push(h[0].1.clone());
            if h[0].1 == "Bearer t1" {
                bail!("HTTP 401: {{\"error\":\"Sign in again\"}}")
            }
            Ok(json!({"ok": true}))
        };
        let v = renewing(&endpoint, send, || token.set(2)).unwrap();
        assert_eq!(v["ok"], true);
        assert_eq!(*sent.borrow(), ["Bearer t1", "Bearer t2"]);

        // Refused again: sent twice in all, and the refusal is the answer.
        let tries = Cell::new(0);
        let refused = |_: &str, _: &[(String, String)]| -> Result<Value> {
            tries.set(tries.get() + 1);
            bail!("HTTP 401: Sign in again")
        };
        assert!(renewing(&endpoint, refused, || {}).is_err());
        assert_eq!(tries.get(), 2);

        // A key of the person's own refused by its service: no Projord sign-in to renew.
        tries.set(0);
        let other = || Ok(("https://example.com/v1/chat/completions".to_string(), vec![]));
        assert!(renewing(&other, refused, || panic!("not Projord's sign-in")).is_err());
        assert_eq!(tries.get(), 1);
    }

    #[test]
    fn requests_carry_projords_hint() {
        let body = one_shot(crate::projord::OWN_MODEL, "sys", "hi");
        assert_eq!(body["model"], crate::projord::OWN_MODEL);
        assert_eq!(body["projord"], crate::projord::hint().json());
        assert_eq!(body["messages"][1]["content"], "hi");
    }

    /// Hosts of other companies' AI services: models, AI search and embeddings. Written in pieces
    /// so this list isn't itself a match.
    const OUTSIDE_AI: &[(&str, &str)] = &[
        ("api.openai", ".com"),
        ("api.anthropic", ".com"),
        ("generativelanguage.googleapis", ".com"),
        ("aiplatform.googleapis", ".com"),
        ("vertexaisearch.cloud.google", ".com"),
        ("openrouter", ".ai"),
        ("api.perplexity", ".ai"),
        ("api.parallel", ".ai"),
        ("api.tavily", ".com"),
        ("api.search.brave", ".com"),
        ("api.exa", ".ai"),
        ("api.voyageai", ".com"),
        ("api.mistral", ".ai"),
        ("api.groq", ".com"),
        ("api.together", ".xyz"),
        ("api.cohere", ".com"),
        ("api.deepseek", ".com"),
        ("api.x", ".ai"),
    ];

    /// Places allowed to name one of those hosts: (file, host, why), the host in pieces too. Add
    /// one only with the reason beside it.
    const ALLOWED: &[(&str, &str, &str)] = &[
        ("src/own_ai.rs", concat!("api.anthropic", ".com"), "the person's own Anthropic key, chosen by voice"),
        ("src/own_ai.rs", concat!("api.openai", ".com"), "the person's own OpenAI key, chosen by voice"),
        ("src/own_ai.rs", concat!("generativelanguage.googleapis", ".com"), "the person's own Google key, chosen by voice"),
        ("src/own_ai.rs", concat!("openrouter", ".ai"), "the person's own OpenRouter key, chosen by voice"),
    ];

    /// Every AI request goes to Projord, this computer or the service whose key the person chose:
    /// no other company's AI host appears in Panoram's code (src/, overlay-hook/, cloud/, build.rs,
    /// Cargo.toml), outside [`ALLOWED`].
    #[test]
    fn no_other_companys_ai() {
        fn walk(dir: &std::path::Path, out: &mut Vec<std::path::PathBuf>) {
            let Ok(rd) = std::fs::read_dir(dir) else { return };
            for e in rd.flatten() {
                let p = e.path();
                let name = p.file_name().and_then(|n| n.to_str()).unwrap_or("");
                if p.is_dir() {
                    if !matches!(name, "node_modules" | "target" | ".wrangler") {
                        walk(&p, out);
                    }
                } else if matches!(p.extension().and_then(|x| x.to_str()), Some("rs" | "js" | "mjs" | "ts" | "toml" | "json" | "c" | "cpp" | "h" | "py")) {
                    out.push(p);
                }
            }
        }
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
        let mut files = vec![root.join("build.rs"), root.join("Cargo.toml")];
        for d in ["src", "overlay-hook", "cloud"] {
            walk(&root.join(d), &mut files);
        }
        assert!(files.len() > 100, "found only {} files", files.len());
        let mut found = Vec::new();
        for f in &files {
            let Ok(text) = std::fs::read_to_string(f) else { continue };
            let rel = f.strip_prefix(root).unwrap().to_string_lossy().replace('\\', "/");
            for (a, b) in OUTSIDE_AI {
                let host = format!("{a}{b}");
                if text.contains(&host) && !ALLOWED.iter().any(|(file, h, _)| *file == rel && *h == host) {
                    found.push(format!("{rel}: {host}"));
                }
            }
        }
        assert!(found.is_empty(), "another company's AI is named here:\n{}", found.join("\n"));
    }
}

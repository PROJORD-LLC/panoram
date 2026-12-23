//! Signing in to a connected service through the browser, the way MCP's authorization spec lays
//! out (OAuth 2.1 for a desktop app):
//!
//! 1. Find who signs people in: the server's 401 names its "protected resource" document, which
//!    names the sign-in server; that server's own document gives its addresses.
//! 2. Introduce Panoram to it: by Panoram's published client document where the server takes
//!    those (once it's published), else by registering (dynamic client registration).
//! 3. Open the service's own sign-in page in the browser. It sends the browser back to a one-time
//!    address on this computer (127.0.0.1), with a code that only this sign-in can use (PKCE).
//! 4. Swap the code for tokens, kept in this computer's credential store (as the Projord sign-in
//!    is, account.rs), never in a file. They're refreshed when they run out. When someone is
//!    signed in to Projord they then move into the Projord account (in_account.rs), sealed so
//!    only the person's devices can read them; a device renews them while it holds the
//!    account's renewal lock, so two computers never renew at once.
//!
//! Panoram never sees the person's password: it's typed on the service's own page.

use super::mcp::Unauthorized;
use anyhow::{anyhow, bail, Context, Result};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::io::{BufRead, BufReader, Write};
use std::time::{Duration, Instant};

/// Panoram's client document for servers that take one (MCP "client ID metadata documents"). Only
/// used once it's published at this address (docs/connector-client.json is its text).
pub const CLIENT_DOCUMENT: &str = "https://projord.com/panoram/connector-client.json";
const CLIENT_DOCUMENT_PUBLISHED: bool = false;

/// How long the browser sign-in may take.
const SIGN_IN_WAIT: Duration = Duration::from_secs(300);

fn agent() -> &'static ureq::Agent {
    static AGENT: std::sync::OnceLock<ureq::Agent> = std::sync::OnceLock::new();
    AGENT.get_or_init(|| {
        ureq::Agent::config_builder()
            .http_status_as_error(false)
            .timeout_global(Some(Duration::from_secs(20)))
            .user_agent(concat!("Panoram/", env!("CARGO_PKG_VERSION")))
            .build()
            .into()
    })
}

fn get_json(url: &str) -> Option<Value> {
    let mut res = agent().get(url).header("accept", "application/json").call().ok()?;
    if !res.status().is_success() {
        return None;
    }
    res.body_mut().read_json().ok()
}

/// The sign-in server's addresses.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Server {
    pub issuer: String,
    pub authorize: String,
    pub token: String,
    pub register: Option<String>,
    pub revoke: Option<String>,
    pub takes_documents: bool,
    pub sends_iss: bool,
}

/// Where the service signs people in, and what to ask for.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Plan {
    pub server: Server,
    /// The MCP server's address as its own document names it (the `resource` sent with requests).
    pub resource: String,
    pub scope: Option<String>,
}

/// `https://host/a/b` → (`https://host`, `/a/b`).
fn split(url: &str) -> Option<(String, String)> {
    let after = url.find("://")? + 3;
    let slash = url[after..].find('/').map(|i| i + after).unwrap_or(url.len());
    let path = url[slash..].split(['?', '#']).next().unwrap_or("").trim_end_matches('/').to_string();
    Some((url[..slash].to_string(), path))
}

/// Where to look for the protected resource document when the 401 didn't say.
pub fn resource_document_urls(server: &str) -> Vec<String> {
    let Some((origin, path)) = split(server) else { return vec![] };
    let mut v = Vec::new();
    if !path.is_empty() {
        v.push(format!("{origin}/.well-known/oauth-protected-resource{path}"));
    }
    v.push(format!("{origin}/.well-known/oauth-protected-resource"));
    v
}

/// Where to look for the sign-in server's document, in the spec's order.
pub fn server_document_urls(issuer: &str) -> Vec<String> {
    let Some((origin, path)) = split(issuer) else { return vec![] };
    if path.is_empty() {
        vec![format!("{origin}/.well-known/oauth-authorization-server"), format!("{origin}/.well-known/openid-configuration")]
    } else {
        vec![
            format!("{origin}/.well-known/oauth-authorization-server{path}"),
            format!("{origin}/.well-known/openid-configuration{path}"),
            format!("{origin}{path}/.well-known/openid-configuration"),
        ]
    }
}

fn parse_server(v: &Value, issuer: &str) -> Result<Server> {
    let found = v["issuer"].as_str().unwrap_or("");
    if found.trim_end_matches('/') != issuer.trim_end_matches('/') {
        bail!("the sign-in server's document names a different server ({found})");
    }
    let s = |k: &str| v[k].as_str().map(str::to_string);
    let methods: Vec<&str> = v["code_challenge_methods_supported"].as_array().into_iter().flatten().filter_map(|m| m.as_str()).collect();
    // The spec: no S256 listed, no sign-in.
    if !methods.contains(&"S256") {
        bail!("the service's sign-in doesn't offer the protection Panoram needs (PKCE with S256)");
    }
    Ok(Server {
        issuer: found.to_string(),
        authorize: s("authorization_endpoint").ok_or_else(|| anyhow!("the sign-in server has no sign-in page"))?,
        token: s("token_endpoint").ok_or_else(|| anyhow!("the sign-in server has no token address"))?,
        register: s("registration_endpoint"),
        revoke: s("revocation_endpoint"),
        takes_documents: v["client_id_metadata_document_supported"].as_bool().unwrap_or(false),
        sends_iss: v["authorization_response_iss_parameter_supported"].as_bool().unwrap_or(false),
    })
}

/// Works out how to sign in to `server_url`, from what its 401 said.
pub fn discover(server_url: &str, challenge: &Unauthorized) -> Result<Plan> {
    let urls: Vec<String> = challenge.resource_metadata.iter().cloned().chain(resource_document_urls(server_url)).collect();
    let doc = urls
        .iter()
        .find_map(|u| get_json(u))
        .ok_or_else(|| anyhow!("the service doesn't say how to sign in (no protected resource document)"))?;
    let issuer = doc["authorization_servers"][0].as_str().ok_or_else(|| anyhow!("the service doesn't name its sign-in server"))?.to_string();
    let v = server_document_urls(&issuer)
        .iter()
        .find_map(|u| get_json(u))
        .ok_or_else(|| anyhow!("couldn't read the sign-in server's document ({issuer})"))?;
    let server = parse_server(&v, &issuer)?;
    // The resource it names, if it's this server or a parent of it; else the address itself.
    let named = doc["resource"].as_str().unwrap_or("").trim_end_matches('/').to_string();
    let resource = if !named.is_empty() && server_url.starts_with(&named) { named } else { server_url.trim_end_matches('/').to_string() };
    let scope = challenge.scope.clone().or_else(|| {
        let all: Vec<&str> = doc["scopes_supported"].as_array().into_iter().flatten().filter_map(|s| s.as_str()).collect();
        (!all.is_empty()).then(|| all.join(" "))
    });
    Ok(Plan { server, resource, scope })
}

// ───────────────────────────── Tokens ─────────────────────────────

/// What's kept in the credential store for one connected service.
#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
pub struct Tokens {
    pub access: String,
    #[serde(default)]
    pub refresh: Option<String>,
    /// Unix seconds; 0 when the service didn't say.
    #[serde(default)]
    pub expires_at: i64,
    pub client_id: String,
    #[serde(default)]
    pub client_secret: Option<String>,
    pub token_url: String,
    #[serde(default)]
    pub revoke_url: Option<String>,
    pub resource: String,
    pub issuer: String,
    #[serde(default)]
    pub scope: Option<String>,
}

#[cfg(not(feature = "local-servers"))]
const SERVICE: &str = "Panoram";
#[cfg(feature = "local-servers")]
const SERVICE: &str = crate::local_servers::APP_NAME;
/// Each piece kept under the Windows credential store's size limit (2,560 bytes).
const PIECE: usize = 1000;

fn entry(id: &str, n: usize) -> Result<keyring::Entry> {
    Ok(keyring::Entry::new(SERVICE, &format!("connector-{id}-{n}"))?)
}

/// Saves a service's tokens, in pieces small enough for every system's credential store.
pub fn save(id: &str, t: &Tokens) -> Result<()> {
    let text = serde_json::to_string(t)?;
    let chars: Vec<char> = text.chars().collect();
    let pieces: Vec<String> = chars.chunks(PIECE).map(|c| c.iter().collect()).collect();
    let old = load_count(id);
    let fail = |e: keyring::Error| anyhow!("couldn't save the sign-in in this computer's credential store: {e}");
    for (i, p) in pieces.iter().enumerate() {
        entry(id, i + 1)?.set_password(p).map_err(fail)?;
    }
    entry(id, 0)?.set_password(&pieces.len().to_string()).map_err(fail)?;
    for i in pieces.len() + 1..=old {
        if let Ok(e) = entry(id, i) {
            let _ = e.delete_credential();
        }
    }
    Ok(())
}

fn load_count(id: &str) -> usize {
    entry(id, 0).ok().and_then(|e| e.get_password().ok()).and_then(|n| n.parse().ok()).unwrap_or(0)
}

pub fn load(id: &str) -> Option<Tokens> {
    let n = load_count(id);
    if n == 0 {
        return None;
    }
    let mut text = String::new();
    for i in 1..=n {
        text.push_str(&entry(id, i).ok()?.get_password().ok()?);
    }
    serde_json::from_str(&text).ok()
}

/// Forgets a service's tokens, after asking the service to cancel them (when it offers that).
/// One kept in the Projord account is cancelled from here too, then removed from the account.
pub fn forget(id: &str) {
    super::in_account::remove(id);
    if let Some(t) = load(id) {
        revoke(&t);
    }
    delete_here(id);
}

/// Asks the service to cancel a sign-in, where it offers that. Never fails.
pub fn revoke(t: &Tokens) {
    if let Some(url) = &t.revoke_url {
        let token = t.refresh.as_deref().unwrap_or(&t.access);
        let mut form = vec![("token", token), ("client_id", t.client_id.as_str())];
        if t.refresh.is_some() {
            form.push(("token_type_hint", "refresh_token"));
        }
        let _ = agent().post(url).send_form(form);
    }
}

/// Deletes the copy in this computer's credential store, without asking the service anything
/// (the sign-in moved into the Projord account, or was cancelled there).
pub fn delete_here(id: &str) {
    for i in 0..=load_count(id).max(1) {
        if let Ok(e) = entry(id, i) {
            let _ = e.delete_credential();
        }
    }
}

fn now_s() -> i64 {
    chrono::Utc::now().timestamp()
}

/// A token that works now: refreshed first if it has run out (or `force`). None: not signed in,
/// or the sign-in can't be renewed (signing in again is needed). One kept in the Projord account
/// is read from there, and renewed under the account's lock (in_account.rs).
pub fn access(id: &str, force: bool) -> Result<Option<String>> {
    if super::in_account::is_kept(id) {
        return super::in_account::access(id, force);
    }
    let Some(mut t) = load(id) else { return Ok(None) };
    if !force && usable(&t) {
        return Ok(Some(t.access));
    }
    if !refresh(&mut t)? {
        return Ok(None);
    }
    save(id, &t)?;
    Ok(Some(t.access))
}

/// Whether the access token can be used as it is: until a minute before it runs out, or (when
/// the service didn't say) until the service turns it down.
pub fn usable(t: &Tokens) -> bool {
    t.expires_at == 0 || t.expires_at - 60 > now_s()
}

/// Renews a sign-in at the service, in place. Ok(false): the service refused, or there's no
/// renewal key, so signing in again is needed. Err: the service didn't answer.
pub fn refresh(t: &mut Tokens) -> Result<bool> {
    let Some(refresh) = t.refresh.clone() else { return Ok(false) };
    let mut form = vec![
        ("grant_type", "refresh_token".to_string()),
        ("refresh_token", refresh),
        ("client_id", t.client_id.clone()),
        ("resource", t.resource.clone()),
    ];
    if let Some(s) = &t.client_secret {
        form.push(("client_secret", s.clone()));
    }
    let v = match token_request(&t.token_url, &form) {
        Ok(v) => v,
        // Refused (expired or cancelled on the service's side): a new sign-in is needed.
        Err(e) if e.downcast_ref::<Refused>().is_some() => return Ok(false),
        Err(e) => return Err(e),
    };
    take_tokens(t, &v)?;
    Ok(true)
}

/// The sign-in server said no (as opposed to not answering).
#[derive(Debug)]
struct Refused(String);

impl std::fmt::Display for Refused {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "the service's sign-in refused ({})", self.0)
    }
}

impl std::error::Error for Refused {}

fn token_request(url: &str, form: &[(&str, String)]) -> Result<Value> {
    let mut res = agent()
        .post(url)
        .header("accept", "application/json")
        .send_form(form.iter().map(|(k, v)| (*k, v.as_str())))
        .map_err(|e| anyhow!("couldn't reach the service's sign-in ({e})"))?;
    let status = res.status().as_u16();
    let v: Value = res.body_mut().read_json().unwrap_or_default();
    if !(200..300).contains(&status) {
        let why = v["error_description"].as_str().or(v["error"].as_str()).map(str::to_string).unwrap_or(format!("HTTP {status}"));
        return Err(Refused(why).into());
    }
    Ok(v)
}

fn take_tokens(t: &mut Tokens, v: &Value) -> Result<()> {
    t.access = v["access_token"].as_str().ok_or_else(|| anyhow!("the service's sign-in sent no token"))?.to_string();
    if let Some(r) = v["refresh_token"].as_str() {
        t.refresh = Some(r.to_string());
    }
    t.expires_at = v["expires_in"].as_i64().map(|s| now_s() + s).unwrap_or(0);
    if let Some(s) = v["scope"].as_str() {
        t.scope = Some(s.to_string());
    }
    Ok(())
}

// ───────────────────────────── The browser sign-in ─────────────────────────────

fn random_text(bytes: usize) -> String {
    use base64::Engine;
    let mut b = Vec::with_capacity(bytes + 16);
    while b.len() < bytes {
        b.extend_from_slice(uuid::Uuid::new_v4().as_bytes());
    }
    b.truncate(bytes);
    base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(b)
}

/// PKCE: the secret kept here, and its hash sent with the sign-in.
pub fn pkce() -> (String, String) {
    use base64::Engine;
    use sha2::Digest;
    let verifier = random_text(48);
    let challenge = base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(sha2::Sha256::digest(verifier.as_bytes()));
    (verifier, challenge)
}

fn encode(s: &str) -> String {
    let mut out = String::new();
    for b in s.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => out.push(b as char),
            _ => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}

fn decode(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        match b[i] {
            b'+' => out.push(b' '),
            b'%' if i + 2 < b.len() => match std::str::from_utf8(&b[i + 1..i + 3]).ok().and_then(|h| u8::from_str_radix(h, 16).ok()) {
                Some(v) => {
                    out.push(v);
                    i += 2;
                }
                None => out.push(b'%'),
            },
            c => out.push(c),
        }
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// The query of a request line `GET /callback?a=b HTTP/1.1`, as pairs.
pub fn query_of(request_line: &str) -> Vec<(String, String)> {
    let target = request_line.split_whitespace().nth(1).unwrap_or("");
    let q = target.split_once('?').map(|(_, q)| q).unwrap_or("");
    q.split('&')
        .filter(|p| !p.is_empty())
        .map(|p| {
            let (k, v) = p.split_once('=').unwrap_or((p, ""));
            (decode(k), decode(v))
        })
        .collect()
}

/// The service only lets in apps it set up by hand: Panoram can't sign in until Projord has.
#[derive(Debug)]
pub struct NoRegistration;

impl std::fmt::Display for NoRegistration {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("this service only lets in apps it has set up by hand, so Panoram can't sign in to it yet")
    }
}

impl std::error::Error for NoRegistration {}

/// Panoram's registration with the sign-in server: (client id, client secret if it gave one).
fn register(plan: &Plan, redirect: &str) -> Result<(String, Option<String>)> {
    if plan.server.takes_documents && CLIENT_DOCUMENT_PUBLISHED {
        return Ok((CLIENT_DOCUMENT.to_string(), None)); // gate: an identifier, not a request
    }
    let Some(url) = &plan.server.register else { return Err(NoRegistration.into()) };
    let body = serde_json::json!({
        "client_name": "Panoram",
        "client_uri": "https://projord.com/panoram", // gate: an identifier, not a request
        // The plain addresses, as in the published client document (docs/connector-client.json):
        // a server keeps a registration longer than one terms version lasts.
        "tos_uri": crate::config::legal_page!("terms"),
        "policy_uri": crate::config::legal_page!("privacy"),
        "redirect_uris": [redirect],
        "grant_types": ["authorization_code", "refresh_token"],
        "response_types": ["code"],
        "token_endpoint_auth_method": "none",
        "application_type": "native",
        "scope": plan.scope,
    });
    let mut res = agent().post(url).header("accept", "application/json").send_json(&body).map_err(|e| anyhow!("couldn't reach the service's sign-in ({e})"))?;
    let status = res.status().as_u16();
    let v: Value = res.body_mut().read_json().unwrap_or_default();
    if !(200..300).contains(&status) {
        bail!("the service wouldn't register Panoram ({})", v["error_description"].as_str().or(v["error"].as_str()).unwrap_or(&format!("HTTP {status}")));
    }
    let id = v["client_id"].as_str().ok_or_else(|| anyhow!("the service registered Panoram without an id"))?.to_string();
    Ok((id, v["client_secret"].as_str().map(str::to_string)))
}

/// The sign-in page's address.
pub fn authorize_url(plan: &Plan, client_id: &str, redirect: &str, challenge: &str, state: &str) -> String {
    let mut u = format!(
        "{}{}response_type=code&client_id={}&redirect_uri={}&code_challenge={}&code_challenge_method=S256&state={}&resource={}",
        plan.server.authorize,
        if plan.server.authorize.contains('?') { "&" } else { "?" },
        encode(client_id),
        encode(redirect),
        encode(challenge),
        encode(state),
        encode(&plan.resource),
    );
    if let Some(s) = &plan.scope {
        u.push_str(&format!("&scope={}", encode(s)));
    }
    u
}

const PAGE_HEAD: &str = "<!doctype html><meta charset=utf-8><title>Panoram</title><body style=\"font:600 20px system-ui;background:#0b0d12;color:#fff;display:grid;place-items:center;height:90vh;margin:0\">";

/// The whole browser sign-in for a service whose server answered `challenge`. Saves the tokens
/// under `id`. `cancel` stops the wait.
pub fn sign_in(id: &str, server_url: &str, challenge: &Unauthorized, cancel: &std::sync::atomic::AtomicBool) -> Result<()> {
    let mut plan = discover(server_url, challenge)?;
    // More access asked for: what was granted before, and what's asked for now.
    if challenge.insufficient_scope {
        if let Some(old) = load(id).and_then(|t| t.scope) {
            let mut all: Vec<String> = old.split_whitespace().map(str::to_string).collect();
            for s in plan.scope.clone().unwrap_or_default().split_whitespace() {
                if !all.iter().any(|a| a == s) {
                    all.push(s.to_string());
                }
            }
            plan.scope = Some(all.join(" "));
        }
    }
    let listener = std::net::TcpListener::bind("127.0.0.1:0").context("couldn't open the sign-in's return address on this computer")?;
    let port = listener.local_addr()?.port();
    let redirect = format!("http://127.0.0.1:{port}/callback");
    let (client_id, client_secret) = register(&plan, &redirect)?;
    let (verifier, challenge_hash) = pkce();
    let state = random_text(24);
    crate::connect::open_page(&authorize_url(&plan, &client_id, &redirect, &challenge_hash, &state));

    listener.set_nonblocking(true)?;
    let started = Instant::now();
    let code = loop {
        if cancel.load(std::sync::atomic::Ordering::Relaxed) {
            bail!("stopped");
        }
        if started.elapsed() > SIGN_IN_WAIT {
            bail!("the sign-in wasn't finished in time");
        }
        let (mut stream, _) = match listener.accept() {
            Ok(s) => s,
            Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                std::thread::sleep(Duration::from_millis(100));
                continue;
            }
            Err(e) => return Err(e.into()),
        };
        stream.set_nonblocking(false)?;
        stream.set_read_timeout(Some(Duration::from_secs(5)))?;
        let mut line = String::new();
        let _ = BufReader::new(&stream).read_line(&mut line);
        if !line.starts_with("GET /callback") {
            let _ = stream.write_all(b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n");
            continue;
        }
        let q = query_of(&line);
        let get = |k: &str| q.iter().find(|(a, _)| a == k).map(|(_, v)| v.clone());
        let ok = get("state").as_deref() == Some(state.as_str())
            && get("code").is_some()
            // Mix-up protection: the code must come from the server it was asked of.
            && match get("iss") {
                Some(iss) => iss.trim_end_matches('/') == plan.server.issuer.trim_end_matches('/'),
                None => !plan.server.sends_iss,
            };
        let page = format!(
            "{PAGE_HEAD}{}",
            if ok { "You're connected. You can close this tab." } else { "That sign-in didn't go through. You can close this tab." }
        );
        let _ = write!(stream, "HTTP/1.1 200 OK\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{page}", page.len());
        if ok {
            break get("code").unwrap_or_default();
        }
        match get("error") {
            Some(e) if e == "access_denied" => bail!("the sign-in was cancelled"),
            Some(e) => bail!("the service's sign-in refused ({})", get("error_description").unwrap_or(e)),
            None => bail!("the sign-in came back without what Panoram needs"),
        }
    };

    let mut form = vec![
        ("grant_type", "authorization_code".to_string()),
        ("code", code),
        ("redirect_uri", redirect),
        ("client_id", client_id.clone()),
        ("code_verifier", verifier),
        ("resource", plan.resource.clone()),
    ];
    if let Some(s) = &client_secret {
        form.push(("client_secret", s.clone()));
    }
    let v = token_request(&plan.server.token, &form)?;
    let mut t = Tokens {
        client_id,
        client_secret,
        token_url: plan.server.token.clone(),
        revoke_url: plan.server.revoke.clone(),
        resource: plan.resource.clone(),
        issuer: plan.server.issuer.clone(),
        scope: plan.scope.clone(),
        ..Default::default()
    };
    take_tokens(&mut t, &v)?;
    save(id, &t)?;
    // Used from here until it moves into the Projord account (in_account.rs).
    super::in_account::signed_in_here(id);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn looks_in_the_specs_places() {
        assert_eq!(
            resource_document_urls("https://mcp.example.com/mcp"),
            vec!["https://mcp.example.com/.well-known/oauth-protected-resource/mcp", "https://mcp.example.com/.well-known/oauth-protected-resource"]
        );
        assert_eq!(
            server_document_urls("https://access.stripe.com/mcp"),
            vec![
                "https://access.stripe.com/.well-known/oauth-authorization-server/mcp",
                "https://access.stripe.com/.well-known/openid-configuration/mcp",
                "https://access.stripe.com/mcp/.well-known/openid-configuration",
            ]
        );
        assert_eq!(server_document_urls("https://mcp.panomus.com/").len(), 2);
    }

    #[test]
    fn needs_s256_and_the_same_issuer() {
        let v = serde_json::json!({ "issuer": "https://a.com", "authorization_endpoint": "https://a.com/auth", "token_endpoint": "https://a.com/token", "code_challenge_methods_supported": ["S256"] });
        assert!(parse_server(&v, "https://a.com").is_ok());
        assert!(parse_server(&v, "https://b.com").is_err());
        let mut no = v.clone();
        no["code_challenge_methods_supported"] = serde_json::json!(["plain"]);
        assert!(parse_server(&no, "https://a.com").is_err());
    }

    #[test]
    fn builds_the_sign_in_address() {
        let plan = Plan {
            server: Server { authorize: "https://a.com/authorize".into(), ..Default::default() },
            resource: "https://mcp.a.com".into(),
            scope: Some("read write".into()),
        };
        let u = authorize_url(&plan, "id 1", "http://127.0.0.1:5000/callback", "abc", "xyz");
        assert!(u.starts_with("https://a.com/authorize?response_type=code&client_id=id%201&redirect_uri=http%3A%2F%2F127.0.0.1%3A5000%2Fcallback"));
        assert!(u.contains("&code_challenge_method=S256&state=xyz&resource=https%3A%2F%2Fmcp.a.com&scope=read%20write"));
    }

    #[test]
    fn reads_the_return() {
        let q = query_of("GET /callback?code=a%2Fb&state=s+1&iss=https%3A%2F%2Fa.com HTTP/1.1");
        assert_eq!(q, vec![("code".into(), "a/b".into()), ("state".into(), "s 1".into()), ("iss".into(), "https://a.com".into())]);
        assert_eq!(decode("100%"), "100%");
    }

    #[test]
    fn pkce_hash_is_s256() {
        let (v, c) = pkce();
        assert!(v.len() >= 43);
        use base64::Engine;
        use sha2::Digest;
        assert_eq!(c, base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(sha2::Sha256::digest(v.as_bytes())));
    }

    /// Discovery against real services, read only (`-- --ignored live_`).
    #[test]
    #[ignore]
    fn live_discovery() {
        for url in ["https://mcp.panomus.com/mcp", "https://mcp.stripe.com", "https://mcp.notion.com/mcp", "https://ai.todoist.net/mcp"] {
            let mut c = super::super::mcp::Client::new(url, None);
            let e = c.list_tools().expect_err("needs a sign-in");
            let u = e.downcast_ref::<Unauthorized>().cloned().unwrap_or_else(|| panic!("{url}: not a 401: {e:#}"));
            let plan = discover(url, &u).unwrap_or_else(|e| panic!("{url}: {e:#}"));
            eprintln!("{url}: issuer {} resource {} scope {:?} register {:?} documents {}", plan.server.issuer, plan.resource, plan.scope, plan.server.register, plan.server.takes_documents);
            assert!(plan.server.register.is_some(), "{url}");
        }
    }
}

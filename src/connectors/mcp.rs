//! The client side of MCP, the standard connection services offer assistants, over its HTTP
//! transport (Streamable HTTP). Panoram only calls out: it lists a server's tools and calls them.
//!
//! Two protocol revisions are spoken. The current one (2026-07-28) has no handshake and no
//! session: every request is one POST carrying the version, the method (`Mcp-Method`) and, for a
//! tool call, the tool's name (`Mcp-Name`). Servers that predate it answer that with an error;
//! Panoram then falls back once to the 2025-11-25 handshake (`initialize`, a session id) and keeps
//! to it for that server. Either can answer as plain JSON or as a short event stream.

use anyhow::{anyhow, bail, Result};
use serde_json::{json, Value};
use std::io::{BufRead, BufReader};
use std::time::Duration;

pub const MODERN: &str = "2026-07-28";
pub const LEGACY: &str = "2025-11-25";

/// The server wants a sign-in (HTTP 401), or more access than the token has (403
/// `insufficient_scope`). Carries what the `WWW-Authenticate` header said.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Unauthorized {
    pub resource_metadata: Option<String>,
    pub scope: Option<String>,
    pub insufficient_scope: bool,
}

impl std::fmt::Display for Unauthorized {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(if self.insufficient_scope { "the service wants more access than it was given" } else { "the service wants a sign-in" })
    }
}

impl std::error::Error for Unauthorized {}

/// Reads `Bearer resource_metadata="…", scope="…", error="…"`.
pub fn parse_challenge(header: &str) -> Unauthorized {
    let mut u = Unauthorized::default();
    let mut rest = header.trim();
    if rest.len() >= 6 && rest[..6].eq_ignore_ascii_case("bearer") {
        rest = &rest[6..];
    }
    // key="value" or key=value pairs, comma separated.
    let mut s = rest;
    while let Some(eq) = s.find('=') {
        let key = s[..eq].trim().trim_start_matches(',').trim().to_ascii_lowercase();
        let after = &s[eq + 1..];
        let (value, next) = if let Some(q) = after.strip_prefix('"') {
            let end = q.find('"').unwrap_or(q.len());
            (q[..end].to_string(), q.get(end + 1..).unwrap_or(""))
        } else {
            let end = after.find(',').unwrap_or(after.len());
            (after[..end].trim().to_string(), &after[end..])
        };
        match key.as_str() {
            "resource_metadata" => u.resource_metadata = Some(value),
            "scope" => u.scope = Some(value),
            "error" => u.insufficient_scope = value == "insufficient_scope",
            _ => {}
        }
        s = next;
    }
    u
}

/// One of a server's tools, as it describes itself.
#[derive(Debug, Clone, PartialEq)]
pub struct Tool {
    pub name: String,
    pub description: String,
    pub schema: Value,
    /// The server's own hints. They can add a reason to ask the user first, never remove one
    /// (MCP: hints from a server aren't to be trusted for safety).
    pub read_only: Option<bool>,
    pub destructive: Option<bool>,
}

impl Tool {
    fn from(v: &Value) -> Option<Tool> {
        let a = &v["annotations"];
        Some(Tool {
            name: v["name"].as_str()?.to_string(),
            description: v["description"].as_str().unwrap_or("").to_string(),
            schema: v.get("inputSchema").cloned().unwrap_or_else(|| json!({ "type": "object" })),
            read_only: a["readOnlyHint"].as_bool(),
            destructive: a["destructiveHint"].as_bool(),
        })
    }
}

/// What a tool call gave back.
#[derive(Debug, Clone, Default)]
pub struct Output {
    pub text: String,
    /// Pictures it sent: (mime type, base64).
    pub images: Vec<(String, String)>,
    /// Sound and video it sent, for the bar's player (clip/).
    pub clips: Vec<ClipRef>,
    pub structured: Option<Value>,
    pub is_error: bool,
}

/// A sound or video in a tool's answer: its bytes (base64) or a link to them.
#[derive(Debug, Clone, PartialEq)]
pub struct ClipRef {
    pub mime: String,
    pub name: String,
    pub data: Option<String>,
    pub uri: Option<String>,
}

/// Whether a MIME type is sound or video.
fn playable(mime: &str) -> bool {
    let m = mime.to_ascii_lowercase();
    m.starts_with("audio/") || m.starts_with("video/")
}

/// A clip's name for Pano and the AI: the service's name for it, or its file name.
fn clip_name(name: Option<&str>, uri: Option<&str>) -> String {
    if let Some(n) = name.map(str::trim).filter(|n| !n.is_empty()) {
        return n.to_string();
    }
    uri.and_then(|u| u.split(['?', '#']).next())
        .and_then(|u| u.rsplit('/').next())
        .filter(|f| !f.is_empty())
        .unwrap_or("")
        .to_string()
}

/// Turns a `tools/call` result into text for the AI and any pictures.
pub fn output(result: &Value) -> Output {
    let mut out = Output { is_error: result["isError"].as_bool().unwrap_or(false), structured: result.get("structuredContent").cloned(), ..Default::default() };
    let mut parts: Vec<String> = Vec::new();
    for c in result["content"].as_array().into_iter().flatten() {
        match c["type"].as_str() {
            Some("text") => parts.push(c["text"].as_str().unwrap_or("").to_string()),
            Some("image") => {
                if let (Some(m), Some(d)) = (c["mimeType"].as_str(), c["data"].as_str()) {
                    out.images.push((m.to_string(), d.to_string()));
                    parts.push("[a picture]".into());
                }
            }
            Some("audio") => {
                if let (Some(m), Some(d)) = (c["mimeType"].as_str(), c["data"].as_str()) {
                    out.clips.push(ClipRef { mime: m.to_string(), name: String::new(), data: Some(d.to_string()), uri: None });
                    parts.push("[a sound clip]".into());
                }
            }
            Some("resource_link") => {
                let (uri, mime) = (c["uri"].as_str().unwrap_or(""), c["mimeType"].as_str().unwrap_or(""));
                if playable(mime) && uri.starts_with("https://") {
                    let name = clip_name(c["name"].as_str(), Some(uri));
                    out.clips.push(ClipRef { mime: mime.to_string(), name: name.clone(), data: None, uri: Some(uri.to_string()) });
                }
                parts.push(format!("[{}: {}]", c["name"].as_str().unwrap_or("link"), uri));
            }
            Some("resource") => {
                let r = &c["resource"];
                let mime = r["mimeType"].as_str().unwrap_or("");
                if let Some(t) = r["text"].as_str() {
                    parts.push(t.to_string());
                } else if playable(mime) {
                    let uri = r["uri"].as_str();
                    let name = clip_name(r["name"].as_str().or(r["title"].as_str()), uri);
                    if let Some(b) = r["blob"].as_str() {
                        out.clips.push(ClipRef { mime: mime.to_string(), name: name.clone(), data: Some(b.to_string()), uri: None });
                    } else if let Some(u) = uri.filter(|u| u.starts_with("https://")) {
                        out.clips.push(ClipRef { mime: mime.to_string(), name: name.clone(), data: None, uri: Some(u.to_string()) });
                    }
                    let kind = if mime.starts_with("video/") { "a video" } else { "a sound clip" };
                    parts.push(if name.is_empty() { format!("[{kind}]") } else { format!("[{kind}: {name}]") });
                }
            }
            _ => {}
        }
    }
    if parts.is_empty() {
        if let Some(s) = &out.structured {
            parts.push(s.to_string());
        }
    }
    out.text = parts.join("\n");
    out
}

#[derive(Debug, Clone, PartialEq)]
enum Mode {
    /// Not known yet: the current revision is tried first.
    Unknown,
    Modern,
    /// The 2025-11-25 handshake: `ready` once it's done (some servers give no session id).
    Legacy { version: String, session: Option<String>, ready: bool },
}

/// A connection to one MCP server.
pub struct Client {
    url: String,
    token: Option<String>,
    /// Headers the connector's declared settings ask for (settings.rs `Passed`), sent with every
    /// request. Never the authorization header, which is the sign-in's.
    headers: Vec<(String, String)>,
    mode: Mode,
    next: u64,
    /// The service's own icon (an https or data: address), from its handshake or its tools.
    pub icon: Option<String>,
}



fn client_info() -> Value {
    json!({ "name": "Panoram", "title": "Panoram", "version": env!("CARGO_PKG_VERSION") })
}

/// An HTTP answer to one POST.
struct Reply {
    status: u16,
    session: Option<String>,
    /// The JSON-RPC message answering our id, if one came.
    message: Option<Value>,
    challenge: Option<String>,
    body: String,
}

/// The first PNG or JPEG in an MCP `icons` list (on server info or a tool).
fn icon_of(v: &Value) -> Option<String> {
    v["icons"].as_array()?.iter().find_map(|i| {
        let src = i["src"].as_str()?;
        let mime = i["mimeType"].as_str().unwrap_or("");
        let pic = matches!(mime, "image/png" | "image/jpeg") || src.starts_with("data:image/png") || src.starts_with("data:image/jpeg") || src.ends_with(".png") || src.ends_with(".jpg");
        (pic && (src.starts_with("https://") || src.starts_with("data:"))).then(|| src.to_string())
    })
}

impl Client {
    pub fn new(url: &str, token: Option<String>) -> Client {
        Client { url: url.to_string(), token, headers: vec![], mode: Mode::Unknown, next: 1, icon: None }
    }

    /// Sends these headers with every request (a connector's declared settings).
    pub fn with_headers(mut self, headers: Vec<(String, String)>) -> Client {
        self.headers = headers.into_iter().filter(|(n, _)| !n.eq_ignore_ascii_case("authorization")).collect();
        self
    }

    pub fn set_token(&mut self, token: Option<String>) {
        self.token = token;
    }

    /// Calls a method and returns its `result`.
    pub fn request(&mut self, method: &str, params: Value) -> Result<Value> {
        match self.mode.clone() {
            Mode::Modern => self.modern(method, params).and_then(|r| r.ok_or_else(|| anyhow!("the service didn't answer"))),
            Mode::Legacy { .. } => self.legacy(method, params, true),
            Mode::Unknown => match self.modern(method, params.clone()) {
                Ok(Some(v)) => {
                    self.mode = Mode::Modern;
                    Ok(v)
                }
                // Not understood: an older server. Its handshake, then the request again.
                Ok(None) => {
                    self.mode = Mode::Legacy { version: LEGACY.into(), session: None, ready: false };
                    self.legacy(method, params, true)
                }
                Err(e) => Err(e),
            },
        }
    }

    /// The current revision: Ok(None) when the server didn't understand it (an older server).
    fn modern(&mut self, method: &str, mut params: Value) -> Result<Option<Value>> {
        if !params.is_object() {
            params = json!({});
        }
        params["_meta"]["io.modelcontextprotocol/protocolVersion"] = json!(MODERN);
        params["_meta"]["io.modelcontextprotocol/clientInfo"] = client_info();
        params["_meta"]["io.modelcontextprotocol/clientCapabilities"] = json!({});
        let id = self.id();
        let name = params["name"].as_str().map(str::to_string);
        let body = json!({ "jsonrpc": "2.0", "id": id, "method": method, "params": params });
        let r = self.post(&body, method, name.as_deref(), MODERN, None, Some(id))?;
        auth_error(&r)?;
        match r.message {
            Some(m) if m.get("result").is_some() => Ok(Some(m["result"].clone())),
            Some(m) => {
                let code = m["error"]["code"].as_i64().unwrap_or(0);
                // Errors only the current revision sends mean it was understood.
                if self.mode == Mode::Modern || matches!(code, -32020..=-32010) {
                    bail!("{}", rpc_message(&m));
                }
                Ok(None)
            }
            None if self.mode == Mode::Unknown && (400..500).contains(&r.status) => Ok(None),
            None => bail!("the service answered HTTP {}{}", r.status, snippet(&r.body)),
        }
    }

    /// The 2025-11-25 revision: a handshake first, then requests in its session.
    fn legacy(&mut self, method: &str, params: Value, retry: bool) -> Result<Value> {
        if !matches!(&self.mode, Mode::Legacy { ready: true, .. }) {
            self.handshake()?;
        }
        let (version, session) = match &self.mode {
            Mode::Legacy { version, session, .. } => (version.clone(), session.clone()),
            _ => (LEGACY.to_string(), None),
        };
        let id = self.id();
        let name = params["name"].as_str().map(str::to_string);
        let body = json!({ "jsonrpc": "2.0", "id": id, "method": method, "params": params });
        let r = self.post(&body, method, name.as_deref(), &version, session.as_deref(), Some(id))?;
        auth_error(&r)?;
        // The session ended on the server's side: a new handshake, once.
        if r.status == 404 && session.is_some() && retry {
            self.mode = Mode::Legacy { version: LEGACY.into(), session: None, ready: false };
            self.handshake()?;
            return self.legacy(method, params, false);
        }
        match r.message {
            Some(m) if m.get("result").is_some() => Ok(m["result"].clone()),
            Some(m) => bail!("{}", rpc_message(&m)),
            None => bail!("the service answered HTTP {}{}", r.status, snippet(&r.body)),
        }
    }

    fn handshake(&mut self) -> Result<()> {
        let id = self.id();
        let body = json!({
            "jsonrpc": "2.0", "id": id, "method": "initialize",
            "params": { "protocolVersion": LEGACY, "capabilities": {}, "clientInfo": client_info() }
        });
        let r = self.post(&body, "initialize", None, LEGACY, None, Some(id))?;
        auth_error(&r)?;
        let m = r.message.ok_or_else(|| anyhow!("the service didn't answer the MCP handshake (HTTP {}){}", r.status, snippet(&r.body)))?;
        if m.get("result").is_none() {
            bail!("{}", rpc_message(&m));
        }
        // The version the server chose (it may be older than the one asked for).
        let version = m["result"]["protocolVersion"].as_str().unwrap_or(LEGACY).to_string();
        self.icon = icon_of(&m["result"]["serverInfo"]);
        self.mode = Mode::Legacy { version: version.clone(), session: r.session.clone(), ready: true };
        let note = json!({ "jsonrpc": "2.0", "method": "notifications/initialized" });
        let _ = self.post(&note, "notifications/initialized", None, &version, r.session.as_deref(), None);
        Ok(())
    }

    fn id(&mut self) -> u64 {
        self.next += 1;
        self.next
    }

    fn post(&self, body: &Value, method: &str, name: Option<&str>, version: &str, session: Option<&str>, id: Option<u64>) -> Result<Reply> {
        // The shared client (llm.rs), with a connector's own time limits.
        let mut req = crate::llm::agent()
            .post(&self.url)
            .config()
            .timeout_connect(Some(Duration::from_secs(10)))
            .timeout_global(Some(Duration::from_secs(60)))
            .build()
            .header("accept", "application/json, text/event-stream")
            .header("content-type", "application/json")
            .header("mcp-protocol-version", version)
            .header("mcp-method", method);
        if let Some(n) = name {
            req = req.header("mcp-name", header_value(n));
        }
        if let Some(s) = session {
            req = req.header("mcp-session-id", s);
        }
        for (n, v) in &self.headers {
            req = req.header(n.as_str(), v.as_str());
        }
        if let Some(t) = &self.token {
            req = req.header("authorization", format!("Bearer {t}"));
        }
        let mut res = req.send(body.to_string()).map_err(|e| anyhow!("couldn't reach the service ({e})"))?;
        let status = res.status().as_u16();
        let headers = res.headers();
        let session = headers.get("mcp-session-id").and_then(|v| v.to_str().ok()).map(str::to_string);
        let challenge = headers.get("www-authenticate").and_then(|v| v.to_str().ok()).map(str::to_string);
        let kind = headers.get("content-type").and_then(|v| v.to_str().ok()).unwrap_or("").to_ascii_lowercase();
        let (message, text) = if kind.starts_with("text/event-stream") {
            let reader = BufReader::new(res.body_mut().as_reader());
            (read_events(reader, id), String::new())
        } else {
            let text = res.body_mut().read_to_string().unwrap_or_default();
            let v: Option<Value> = serde_json::from_str(&text).ok();
            let m = match v {
                Some(Value::Array(list)) => list.into_iter().find(|m| answers(m, id)),
                Some(m) if answers(&m, id) || (id.is_some() && m.get("error").is_some()) => Some(m),
                _ => None,
            };
            (m, text)
        };
        Ok(Reply { status, session, message, challenge, body: text })
    }
}

fn answers(m: &Value, id: Option<u64>) -> bool {
    id.is_some_and(|id| m["id"].as_u64() == Some(id) || m["id"].as_str() == Some(&id.to_string())) && (m.get("result").is_some() || m.get("error").is_some())
}

/// The first event in a stream that answers `id`. Notifications and requests from the server on
/// the way are passed over.
fn read_events(reader: impl BufRead, id: Option<u64>) -> Option<Value> {
    let mut data = String::new();
    for line in reader.lines() {
        let Ok(line) = line else { break };
        let line = line.trim_end_matches('\r');
        if line.is_empty() {
            if !data.is_empty() {
                if let Ok(m) = serde_json::from_str::<Value>(&data) {
                    if answers(&m, id) {
                        return Some(m);
                    }
                }
                data.clear();
            }
            continue;
        }
        if let Some(d) = line.strip_prefix("data:") {
            if !data.is_empty() {
                data.push('\n');
            }
            data.push_str(d.strip_prefix(' ').unwrap_or(d));
        }
    }
    if !data.is_empty() {
        return serde_json::from_str::<Value>(&data).ok().filter(|m| answers(m, id));
    }
    None
}

/// A header value: as is when it's plain ASCII, else the encoded form the spec gives.
fn header_value(s: &str) -> String {
    if s.bytes().all(|b| (0x20..0x7f).contains(&b)) {
        s.to_string()
    } else {
        use base64::Engine;
        format!("=?base64?{}?=", base64::engine::general_purpose::STANDARD.encode(s))
    }
}

fn auth_error(r: &Reply) -> Result<()> {
    let insufficient = r.status == 403 && r.challenge.as_deref().is_some_and(|c| c.contains("insufficient_scope"));
    if r.status == 401 || insufficient {
        let mut u = r.challenge.as_deref().map(parse_challenge).unwrap_or_default();
        u.insufficient_scope |= insufficient;
        return Err(u.into());
    }
    Ok(())
}

fn rpc_message(m: &Value) -> String {
    let e = &m["error"];
    format!("{} (code {})", e["message"].as_str().unwrap_or("the service refused"), e["code"].as_i64().unwrap_or(0))
}

fn snippet(body: &str) -> String {
    let b: String = body.split_whitespace().collect::<Vec<_>>().join(" ").chars().take(160).collect();
    if b.is_empty() { String::new() } else { format!(": {b}") }
}

impl Client {
    /// Every tool the server offers (following its pages).
    pub fn list_tools(&mut self) -> Result<Vec<Tool>> {
        let mut tools = Vec::new();
        let mut cursor: Option<String> = None;
        for _ in 0..20 {
            let params = match &cursor {
                Some(c) => json!({ "cursor": c }),
                None => json!({}),
            };
            let r = self.request("tools/list", params)?;
            for t in r["tools"].as_array().into_iter().flatten() {
                if self.icon.is_none() {
                    self.icon = icon_of(t);
                }
            }
            tools.extend(r["tools"].as_array().into_iter().flatten().filter_map(Tool::from));
            cursor = r["nextCursor"].as_str().filter(|c| !c.is_empty()).map(str::to_string);
            if cursor.is_none() {
                break;
            }
        }
        Ok(tools)
    }

    pub fn call_tool(&mut self, name: &str, arguments: Value) -> Result<Output> {
        let args = if arguments.is_object() { arguments } else { json!({}) };
        let r = self.request("tools/call", json!({ "name": name, "arguments": args }))?;
        if r["resultType"].as_str() == Some("input_required") {
            bail!("the service needs the person to answer something Panoram can't show yet");
        }
        Ok(output(&r))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_a_picture_icon() {
        let v = json!({ "icons": [
            { "src": "https://example.com/i.svg", "mimeType": "image/svg+xml" },
            { "src": "https://example.com/i.png", "mimeType": "image/png" }
        ]});
        assert_eq!(icon_of(&v).as_deref(), Some("https://example.com/i.png"));
        assert_eq!(icon_of(&json!({ "icons": [{ "src": "http://example.com/i.png" }] })), None, "https only");
        assert_eq!(icon_of(&json!({})), None);
    }

    #[test]
    fn reads_challenges() {
        let u = parse_challenge(r#"Bearer realm="OAuth", resource_metadata="https://mcp.panomus.com/.well-known/oauth-protected-resource", scope="panomus:read""#);
        assert_eq!(u.resource_metadata.as_deref(), Some("https://mcp.panomus.com/.well-known/oauth-protected-resource"));
        assert_eq!(u.scope.as_deref(), Some("panomus:read"));
        assert!(!u.insufficient_scope);
        let u = parse_challenge(r#"Bearer error="insufficient_scope", scope="a b""#);
        assert!(u.insufficient_scope);
        assert_eq!(u.scope.as_deref(), Some("a b"));
        assert_eq!(parse_challenge("Bearer").resource_metadata, None);
    }

    #[test]
    fn reads_an_event_stream() {
        let s = "event: message\ndata: {\"jsonrpc\":\"2.0\",\"method\":\"notifications/progress\"}\n\ndata: {\"jsonrpc\":\"2.0\",\"id\":7,\n data: \"result\":{\"ok\":true}}\n\n";
        // Split data lines join with a new line, which JSON allows between tokens.
        let m = read_events(std::io::Cursor::new(s.replace("\n data", "\ndata")), Some(7)).unwrap();
        assert_eq!(m["result"]["ok"], true);
        assert!(read_events(std::io::Cursor::new("data: {\"id\":3,\"result\":{}}\n\n"), Some(4)).is_none());
    }

    #[test]
    fn turns_results_into_text_and_pictures() {
        let o = output(&json!({ "content": [
            { "type": "text", "text": "Now playing" },
            { "type": "image", "mimeType": "image/png", "data": "AAAA" }
        ]}));
        assert_eq!(o.text, "Now playing\n[a picture]");
        assert_eq!(o.images.len(), 1);
        assert!(!o.is_error);
        let o = output(&json!({ "content": [], "structuredContent": { "n": 3 }, "isError": true }));
        assert!(o.is_error);
        assert_eq!(o.text, "{\"n\":3}");
    }

    #[test]
    fn finds_sound_and_video_to_play() {
        let o = output(&json!({ "content": [
            { "type": "audio", "mimeType": "audio/mpeg", "data": "SUQz" },
            { "type": "resource", "resource": { "uri": "https://cdn.example.com/brief.mp4", "mimeType": "video/mp4", "name": "Briefing" } },
            { "type": "resource", "resource": { "uri": "file:///x.ogg", "mimeType": "audio/ogg", "blob": "T2dnUw==" } },
            { "type": "resource_link", "uri": "https://cdn.example.com/a/song.m4a?sig=1", "mimeType": "audio/mp4" },
            { "type": "resource_link", "uri": "http://plain.example.com/x.mp3", "mimeType": "audio/mpeg", "name": "x" },
            { "type": "resource_link", "uri": "https://example.com/doc.pdf", "mimeType": "application/pdf", "name": "Doc" }
        ]}));
        assert_eq!(o.clips.len(), 4, "{:?}", o.clips);
        assert_eq!(o.clips[0].data.as_deref(), Some("SUQz"));
        assert_eq!((o.clips[1].name.as_str(), o.clips[1].uri.as_deref()), ("Briefing", Some("https://cdn.example.com/brief.mp4")));
        assert_eq!((o.clips[2].name.as_str(), o.clips[2].data.as_deref()), ("x.ogg", Some("T2dnUw==")));
        assert_eq!(o.clips[3].name, "song.m4a");
        // A plain http link and a PDF aren't played.
        assert!(o.text.contains("[a video: Briefing]"), "{}", o.text);
    }

    #[test]
    fn hints_come_through() {
        let t = Tool::from(&json!({ "name": "refund", "annotations": { "destructiveHint": true } })).unwrap();
        assert_eq!(t.destructive, Some(true));
        assert_eq!(t.read_only, None);
        assert_eq!(header_value("list"), "list");
        assert!(header_value("café").starts_with("=?base64?"));
    }

    /// Against a real server with no sign-in (DeepWiki): `cargo test --profile quick -- --ignored live_`.
    #[test]
    #[ignore]
    fn live_lists_and_calls_tools() {
        let mut c = Client::new("https://mcp.deepwiki.com/mcp", None);
        let tools = c.list_tools().expect("tools/list");
        eprintln!("mode {:?}, {} tools: {:?}", c.mode, tools.len(), tools.iter().map(|t| &t.name).collect::<Vec<_>>());
        assert!(tools.iter().any(|t| t.name == "read_wiki_structure"));
        let out = c.call_tool("read_wiki_structure", json!({ "repoName": "modelcontextprotocol/rust-sdk" })).expect("tools/call");
        eprintln!("{}", out.text.chars().take(300).collect::<String>());
        assert!(!out.text.is_empty());
    }
}

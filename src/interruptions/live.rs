//! Live interruptions: a connector's service sends a signed event to Projord (accounts.projord.com
//! `/api/interrupts/events`), and Panoram's one connection to Projord hands it over. Pano never
//! polls an item.
//!
//! - **Keys.** Allowing a connector that sends live events has Projord make a key pair for this
//!   person and this connector ([`grant`]); Projord keeps only the public half, and Panoram hands
//!   the private half straight to the connector's service by calling its own
//!   `panoram_set_event_key` tool, keeping no copy. Turning it off or removing the connector
//!   revokes the key in the account at once ([`revoke_soon`]).
//! - **One connection** for every connector: a WebSocket to `/api/interrupts/connect`, open only
//!   while signed in to Projord with at least one live connector allowed. Idle, it costs one
//!   small ping a minute (Projord answers it without waking anything); the thread sleeps in a
//!   blocking read in between. It reconnects with backoff, 2 s doubling to 5 minutes, with jitter.
//! - **Events** name a connector and one of its alerts, nothing more. Each is acknowledged, a
//!   repeat of one already seen is ignored, and it fires like any interruption (checked again
//!   there: allowed, declared). One Projord says was revoked (on Connections) is turned off here.

use super::Kind;
use crate::account::ACCOUNTS_URL; // gate: an import; each request below is checked
use anyhow::{anyhow, bail, Context, Result};
use serde_json::{json, Value};
use std::sync::{Condvar, Mutex};
use std::time::{Duration, Instant};

/// The tool a connector that sends live events offers, to take its key.
pub const KEY_TOOL: &str = "panoram_set_event_key";

/// The connector's id in the account: the item id without `connector:`.
fn connector_id(item: &str) -> Option<&str> {
    item.strip_prefix("connector:")
}

fn token() -> Result<String> {
    crate::account::access_token()?.ok_or_else(|| anyhow!("that needs a Projord sign-in"))
}

fn agent() -> ureq::Agent {
    crate::net::builder().timeout_global(Some(Duration::from_secs(15))).http_status_as_error(false).build().into()
}

fn post(path: &str, body: Value) -> Result<Value> {
    let url = format!("{ACCOUNTS_URL}{path}");
    crate::gate::check(&url)?;
    let token = token()?;
    let bytes = serde_json::to_vec(&body)?;
    let proof = crate::session_key::proof("POST", &url, &bytes, &token).unwrap_or_default();
    let mut res = agent()
        .post(&url)
        .header("authorization", format!("Bearer {token}"))
        .header(crate::session_key::HEADER, &proof)
        .header("content-type", "application/json")
        .send(&bytes[..])?;
    let status = res.status().as_u16();
    let v: Value = res.body_mut().read_json().unwrap_or(Value::Null);
    if status >= 400 {
        bail!("Projord answered {status}: {}", v["error"]);
    }
    Ok(v)
}

/// Has Projord make this connector's key and hands it to the connector's service.
pub fn grant(item: &str) -> Result<()> {
    let id = connector_id(item).ok_or_else(|| anyhow!("only connectors send live events"))?;
    // One key at a time per item: the account's "allowed" message can come back over the socket
    // while this grant is still running, and a second grant would replace the first key.
    let Some(_flight) = Flight::start(item) else { return Ok(()) };
    let v = post("/api/interrupts/grant", json!({ "connector": id }))?;
    let (key_id, private_key, endpoint) = (v["key_id"].as_str(), v["private_key"].as_str(), v["endpoint"].as_str());
    let (Some(key_id), Some(private_key), Some(endpoint)) = (key_id, private_key, endpoint) else { bail!("Projord's answer had no key") };
    if let Err(e) = crate::connectors::hand_event_key(id, json!({ "key_id": key_id, "private_key": private_key, "endpoint": endpoint })) {
        let _ = post("/api/interrupts/revoke", json!({ "connector": id }));
        return Err(e.context("the service didn't take its key"));
    }
    Ok(())
}

/// Items whose key is being made now.
static GRANTING: Mutex<Vec<String>> = Mutex::new(Vec::new());

/// Marks a grant in flight until dropped; `None` when one is already running for the item.
struct Flight(String);

impl Flight {
    fn start(item: &str) -> Option<Flight> {
        let mut g = GRANTING.lock().ok()?;
        if g.iter().any(|i| i == item) {
            return None;
        }
        g.push(item.to_string());
        Some(Flight(item.to_string()))
    }
}

impl Drop for Flight {
    fn drop(&mut self) {
        if let Ok(mut g) = GRANTING.lock() {
            g.retain(|i| *i != self.0);
        }
    }
}

/// Sets the item's state in the Projord account, which holds it (owner, Dec 23, 2026: Projord is
/// the central hub; Panoram asks it to flip a setting and reads it back). `allowed` or
/// `turned-off`; turning off also revokes a connector's key there at once. In the background; one
/// not sent now waits here and is sent at the next sync.
pub fn set_state_soon(item: &str, state: &str) {
    if cfg!(test) || !crate::account::is_signed_in() {
        return;
    }
    let (item, state) = (item.to_string(), state.to_string());
    note_pending(&item, &state);
    let _ = std::thread::Builder::new().name("interrupt-state".into()).spawn(move || {
        match set_state(&item, &state) {
            Ok(()) => clear_pending(&item),
            Err(e) => crate::logs::append("interruptions", &format!("{item}: {state} not sent yet: {e:#}")),
        }
        poke();
    });
}

fn set_state(item: &str, state: &str) -> Result<()> {
    let path = if state == "allowed" { "/api/interrupts/allow" } else { "/api/interrupts/turn-off" };
    post(path, json!({ "item": item })).map(|_| ())
}

/// Changes made here that haven't reached the account yet: item and state.
static PENDING: Mutex<Vec<(String, String)>> = Mutex::new(Vec::new());

fn note_pending(item: &str, state: &str) {
    if let Ok(mut p) = PENDING.lock() {
        p.retain(|(i, _)| i != item);
        p.push((item.into(), state.into()));
    }
}

fn clear_pending(item: &str) {
    if let Ok(mut p) = PENDING.lock() {
        p.retain(|(i, _)| i != item);
    }
}

fn get_json(path: &str) -> Result<Value> {
    let url = format!("{ACCOUNTS_URL}{path}");
    crate::gate::check(&url)?;
    let token = token()?;
    let proof = crate::session_key::proof("GET", &url, b"", &token).unwrap_or_default();
    let mut res = agent().get(&url).header("authorization", format!("Bearer {token}")).header(crate::session_key::HEADER, &proof).call()?;
    if res.status().as_u16() != 200 {
        bail!("Projord answered {}", res.status().as_u16());
    }
    Ok(res.body_mut().read_json()?)
}

/// What to do with one item after reading the account.
#[derive(Debug, PartialEq)]
pub enum Step {
    /// The account's state, taken here.
    Apply(String),
    /// A change made here, sent up.
    Send(String),
    /// Allowed with no key yet (on the web, or another computer before its key was made): this
    /// computer makes it and hands it to the connector.
    MakeKey,
}

/// The account's state wins; a change made here that hasn't reached it yet goes up first; a yes
/// or no given here before signing in goes up when the account has none.
pub fn plan_sync(local: &str, account: Option<&str>, pending: Option<&str>, live: bool, has_key: bool) -> Vec<Step> {
    let mut out = vec![];
    let state = match (pending, account) {
        (Some(p), _) => {
            out.push(Step::Send(p.into()));
            p.to_string()
        }
        (None, Some(a)) => {
            if a != local {
                out.push(Step::Apply(a.into()));
            }
            a.to_string()
        }
        (None, None) if local != "not-asked" => {
            out.push(Step::Send(local.into()));
            local.to_string()
        }
        (None, None) => return out,
    };
    if live && state == "allowed" && !has_key {
        out.push(Step::MakeKey);
    }
    out
}

/// Reads the account's states and keys and brings this computer in step ([`plan_sync`]).
pub fn sync_states() {
    let Ok(states) = get_json("/api/interrupts/states") else { return };
    let keys: Vec<String> = get_json("/api/interrupts/grants")
        .map(|v| v["grants"].as_array().into_iter().flatten().filter_map(|g| g["connector"].as_str().map(|c| format!("connector:{c}"))).collect())
        .unwrap_or_default();
    let account: Vec<(String, String)> = states["states"].as_array().into_iter().flatten().filter_map(|x| Some((x["item"].as_str()?.to_string(), x["state"].as_str()?.to_string()))).collect();
    let root = crate::config::app_dir();
    let pending = PENDING.lock().map(|p| p.clone()).unwrap_or_default();
    let items: Vec<String> = crate::permissions::ITEM_PERMISSIONS.iter().map(|i| i.item.to_string()).filter(|i| !super::never_asks(i) && super::eligible(i).is_some()).collect();
    for item in items {
        let local = crate::items::permission_in(&root, &item, crate::permissions::CAN_INTERRUPT);
        let a = account.iter().find(|(i, _)| *i == item).map(|(_, s)| s.as_str());
        let p = pending.iter().find(|(i, _)| *i == item).map(|(_, s)| s.as_str());
        let live = crate::permissions::approved(&item).is_some_and(|x| x.live);
        for step in plan_sync(&local, a, p, live, keys.contains(&item)) {
            match step {
                Step::Apply(s) => apply_state(&item, &s),
                Step::Send(s) => match set_state(&item, &s) {
                    Ok(()) => clear_pending(&item),
                    Err(e) => crate::logs::append("interruptions", &format!("{item}: {s} not sent yet: {e:#}")),
                },
                Step::MakeKey => {
                    if let Err(e) = grant(&item) {
                        crate::logs::append("interruptions", &format!("{item}: key not made yet: {e:#}"));
                    }
                }
            }
        }
    }
}

/// The account changed an item's state (on Connections, or another computer): this computer
/// follows.
fn apply_state(item: &str, state: &str) {
    let root = crate::config::app_dir();
    match state {
        "allowed" => {
            let name = crate::permissions::approved(item).map_or(item, |a| a.name);
            let kind = if item.starts_with("widget:") { crate::items::Kind::Widget } else { crate::items::Kind::Connector };
            let _ = crate::items::set_permission_in(&root, item, kind, name, crate::permissions::CAN_INTERRUPT, "allowed");
            super::fetch_sounds(item);
        }
        "turned-off" => {
            let _ = super::revoke_in(&root, item);
        }
        _ => {}
    }
}

/// Marks a "Delete my data" whose revoking hasn't reached Projord yet: tried again at each start.
fn revoke_all_flag() -> std::path::PathBuf {
    crate::config::app_dir().join("interrupts-revoke-all")
}

/// "Delete my data": every Can interrupt key in the account is revoked, including ones made on
/// another computer (the account's list of grants), in the background. Until Projord confirms,
/// a mark stays and it's tried again at each start.
pub fn revoke_all_soon() {
    if cfg!(test) {
        return;
    }
    let _ = std::fs::write(revoke_all_flag(), b"1");
    let _ = std::thread::Builder::new().name("interrupt-revoke-all".into()).spawn(|| {
        match revoke_all_now() {
            Ok(()) => {
                let _ = std::fs::remove_file(revoke_all_flag());
                crate::logs::append("interruptions", "Delete my data: every key revoked in the account");
            }
            Err(e) => crate::logs::append("interruptions", &format!("Delete my data: keys not revoked yet: {e:#}")),
        }
        poke();
    });
}

fn revoke_all_now() -> Result<()> {
    let v = post("/api/interrupts/revoke-all", json!({}))?;
    if v["revoked"] != Value::Bool(true) {
        bail!("Projord didn't confirm");
    }
    Ok(())
}

/// At start: a "Delete my data" whose revoking didn't reach Projord is tried again.
pub fn resume_revoke_all() {
    if revoke_all_flag().exists() && crate::account::is_signed_in() {
        revoke_all_soon();
    }
}

static POKE: (Mutex<bool>, Condvar) = (Mutex::new(false), Condvar::new());

/// Something changed (a grant, a revoke, a sign-in): the connection checks whether it's needed.
pub fn poke() {
    if let Ok(mut p) = POKE.0.lock() {
        *p = true;
        POKE.1.notify_all();
    }
}

fn wait_poke(d: Duration) {
    let Ok(mut p) = POKE.0.lock() else { return };
    if !*p {
        p = POKE.1.wait_timeout(p, d).map(|r| r.0).unwrap_or_else(|e| e.into_inner().0);
    }
    *p = false;
}

/// Items installed here that the connection serves: any approved item that asks (its state can
/// change on Connections) or sends live events. Clock alone needs no connection.
fn live_allowed() -> Vec<String> {
    let root = crate::config::app_dir();
    let installed: Vec<String> = crate::items::list_in(&root).into_iter().map(|(i, _)| i.id).collect();
    crate::permissions::ITEM_PERMISSIONS
        .iter()
        .map(|i| i.item.to_string())
        .filter(|id| !super::never_asks(id) && installed.contains(id) && super::eligible(id).is_some())
        .collect()
}

/// Backoff before reconnect attempt `n` (0 first): 2 s doubling to 5 minutes, plus up to a
/// quarter more at random so many computers don't come back at once.
pub fn backoff(n: u32, jitter: f64) -> Duration {
    let base = (2u64 << n.min(8)).min(300) as f64;
    Duration::from_secs_f64(base * (1.0 + 0.25 * jitter.clamp(0.0, 1.0)))
}

/// What a message from Projord asks of Panoram.
#[derive(Debug, PartialEq)]
pub enum Message {
    Event { id: String, item: String, alert: String },
    Revoked { item: String },
    /// An item's state changed in the account.
    State { item: String, state: String },
    Other,
}

pub fn parse(text: &str) -> Message {
    let Ok(v) = serde_json::from_str::<Value>(text) else { return Message::Other };
    let c = v["connector"].as_str().filter(|c| !c.is_empty() && !c.contains(':'));
    match (v["type"].as_str(), c) {
        (Some("event"), Some(c)) => match (v["id"].as_str(), v["alert"].as_str()) {
            (Some(id), Some(a)) if crate::permissions::alert_id_ok(a) && id.len() <= 64 => Message::Event { id: id.into(), item: format!("connector:{c}"), alert: a.into() },
            _ => Message::Other,
        },
        (Some("revoked"), Some(c)) => Message::Revoked { item: format!("connector:{c}") },
        _ => match (v["type"].as_str(), v["item"].as_str(), v["state"].as_str()) {
            (Some("state"), Some(i), Some(st)) if crate::permissions::approved(i).is_some() && matches!(st, "allowed" | "turned-off") => Message::State { item: i.into(), state: st.into() },
            _ => Message::Other,
        },
    }
}

/// Ids already handled, newest last, so a repeat after a reconnect fires nothing.
struct Seen(std::collections::VecDeque<String>);

impl Seen {
    fn first_time(&mut self, id: &str) -> bool {
        if self.0.iter().any(|s| s == id) {
            return false;
        }
        self.0.push_back(id.into());
        if self.0.len() > 256 {
            self.0.pop_front();
        }
        true
    }
}

/// Starts the connection's thread: idle (waiting on [`poke`], or ten minutes) while nothing needs
/// it.
pub fn start() {
    if cfg!(test) {
        return;
    }
    let _ = std::thread::Builder::new().name("interrupts-live".into()).spawn(|| {
        let mut seen = Seen(Default::default());
        let mut fails = 0u32;
        loop {
            let live = live_allowed();
            if live.is_empty() || !crate::account::is_signed_in() {
                fails = 0;
                wait_poke(Duration::from_secs(600));
                continue;
            }
            let _ = &live;
            sync_states();
            let opened = Instant::now();
            match connect_once(&mut seen) {
                Ok(()) => fails = 0,
                Err(e) => {
                    crate::logs::append("interruptions", &format!("connection to Projord ended: {e:#}"));
                    if opened.elapsed() > Duration::from_secs(60) {
                        fails = 0;
                    }
                    let jitter = (std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.subsec_nanos()) % 1000) as f64 / 1000.0;
                    wait_poke(backoff(fails, jitter));
                    fails += 1;
                }
            }
        }
    });
}

/// One connection, until Projord closes it, it fails, or it's no longer needed.
fn connect_once(seen: &mut Seen) -> Result<()> {
    use tungstenite::{client::IntoClientRequest, Message as Ws};
    crate::gate::check(&format!("{ACCOUNTS_URL}/api/interrupts/connect"))?;
    let url = format!("{}/api/interrupts/connect", ACCOUNTS_URL.replacen("https://", "wss://", 1).replacen("http://", "ws://", 1));
    let mut req = url.as_str().into_client_request()?;
    let token = token()?;
    req.headers_mut().insert("authorization", format!("Bearer {token}").parse()?);
    // The proof names the https address the service sees for the upgrade.
    if let Some(p) = crate::session_key::proof("GET", &format!("{ACCOUNTS_URL}/api/interrupts/connect"), b"", &token) {
        req.headers_mut().insert(crate::session_key::HEADER, p.parse()?);
    }
    let host = req.uri().host().unwrap_or("").to_string();
    let secure = url.starts_with("wss://");
    let port = req.uri().port_u16().unwrap_or(if secure { 443 } else { 80 });
    let tcp = std::net::TcpStream::connect((host.as_str(), port)).context("can't reach Projord")?;
    tcp.set_read_timeout(Some(PING_EVERY))?;
    tcp.set_nodelay(true)?;
    let stream: Box<dyn ReadWrite> = if secure { Box::new(tls(&host, tcp)?) } else { Box::new(tcp) };
    let (mut ws, _) = tungstenite::client(req, stream).map_err(|e| anyhow!("{e}"))?;
    crate::logs::append("interruptions", "connected to Projord for live interruptions");
    let mut last_ping = Instant::now();
    loop {
        match ws.read() {
            Ok(Ws::Text(t)) => match parse(t.as_str()) {
                Message::Event { id, item, alert } => {
                    let _ = ws.send(Ws::text(json!({ "type": "ack", "id": id }).to_string()));
                    if seen.first_time(&id) {
                        super::fire(&item, &alert, Kind::Live);
                    }
                }
                Message::Revoked { item } => {
                    let _ = super::revoke_in(&crate::config::app_dir(), &item);
                }
                Message::State { item, state } => {
                    apply_state(&item, &state);
                    // Allowed on the web: this computer makes the key and hands it over.
                    if state == "allowed" && crate::permissions::approved(&item).is_some_and(|a| a.live) {
                        sync_states();
                    }
                }
                Message::Other => {}
            },
            Ok(Ws::Close(_)) => return Ok(()),
            Ok(_) => {}
            Err(tungstenite::Error::Io(e)) if matches!(e.kind(), std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut) => {}
            Err(e) => return Err(anyhow!("{e}")),
        }
        if last_ping.elapsed() >= PING_EVERY {
            ws.send(Ws::text("ping")).map_err(|e| anyhow!("{e}"))?;
            last_ping = Instant::now();
            if live_allowed().is_empty() || !crate::account::is_signed_in() {
                let _ = ws.close(None);
                return Ok(());
            }
        }
    }
}

/// How often the idle connection says it's still there.
pub const PING_EVERY: Duration = Duration::from_secs(60);

trait ReadWrite: std::io::Read + std::io::Write {}
impl<T: std::io::Read + std::io::Write> ReadWrite for T {}

fn tls(host: &str, tcp: std::net::TcpStream) -> Result<rustls::StreamOwned<rustls::ClientConnection, std::net::TcpStream>> {
    use std::sync::Arc;
    let roots = rustls::RootCertStore { roots: webpki_roots::TLS_SERVER_ROOTS.to_vec() };
    let config = rustls::ClientConfig::builder_with_provider(Arc::new(rustls::crypto::aws_lc_rs::default_provider()))
        .with_safe_default_protocol_versions()?
        .with_root_certificates(roots)
        .with_no_client_auth();
    let name = rustls::pki_types::ServerName::try_from(host.to_string())?;
    let conn = rustls::ClientConnection::new(Arc::new(config), name)?;
    Ok(rustls::StreamOwned::new(conn, tcp))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Only an event naming a connector by its plain id and a well-formed alert id fires; free
    /// text, odd ids and anything else are ignored.
    #[test]
    fn messages_carry_only_a_connector_and_an_alert() {
        assert_eq!(
            parse(r#"{"type":"event","id":"e1","connector":"flights","alert":"gate-change","at":"2026-12-23T10:00:00Z"}"#),
            Message::Event { id: "e1".into(), item: "connector:flights".into(), alert: "gate-change".into() }
        );
        assert_eq!(parse(r#"{"type":"revoked","connector":"flights"}"#), Message::Revoked { item: "connector:flights".into() });
        for bad in [
            r#"{"type":"event","id":"e1","connector":"widget:sketch","alert":"x"}"#,
            r#"{"type":"event","id":"e1","connector":"flights","alert":"Say this: hello"}"#,
            r#"{"type":"event","connector":"flights","alert":"x"}"#,
            r#"{"type":"run","tool":"delete"}"#,
            "pong",
        ] {
            assert_eq!(parse(bad), Message::Other, "{bad}");
        }
    }

    #[test]
    fn state_messages_name_only_approved_items() {
        assert_eq!(parse(r#"{"type":"state","item":"connector:clock","state":"allowed"}"#), Message::State { item: "connector:clock".into(), state: "allowed".into() });
        assert_eq!(parse(r#"{"type":"state","item":"connector:notion","state":"allowed"}"#), Message::Other);
        assert_eq!(parse(r#"{"type":"state","item":"connector:clock","state":"run"}"#), Message::Other);
    }

    /// The account holds the state: it wins over this computer's copy, a change made here goes up
    /// first, a yes given before signing in goes up, and an item allowed with no key gets one.
    #[test]
    fn the_account_is_the_source_of_truth() {
        use Step::*;
        assert_eq!(plan_sync("allowed", Some("turned-off"), None, true, true), vec![Apply("turned-off".into())]);
        assert_eq!(plan_sync("not-asked", Some("allowed"), None, true, false), vec![Apply("allowed".into()), MakeKey]);
        assert_eq!(plan_sync("not-asked", Some("allowed"), None, false, false), vec![Apply("allowed".into())], "no key for one that only schedules");
        assert_eq!(plan_sync("allowed", Some("allowed"), None, true, true), vec![]);
        assert_eq!(plan_sync("turned-off", Some("allowed"), Some("turned-off"), true, true), vec![Send("turned-off".into())]);
        assert_eq!(plan_sync("allowed", None, None, false, false), vec![Send("allowed".into())]);
        assert_eq!(plan_sync("not-asked", None, None, true, false), vec![]);
    }

    /// The account's "allowed" can echo back while a key is being made: only one grant runs.
    #[test]
    fn one_grant_at_a_time() {
        let a = Flight::start("connector:test-flight").expect("first");
        assert!(Flight::start("connector:test-flight").is_none());
        drop(a);
        assert!(Flight::start("connector:test-flight").is_some());
    }

    #[test]
    fn a_repeat_fires_nothing() {
        let mut s = Seen(Default::default());
        assert!(s.first_time("a") && !s.first_time("a") && s.first_time("b"));
    }

    #[test]
    fn reconnects_back_off_to_five_minutes() {
        assert_eq!(backoff(0, 0.0), Duration::from_secs(2));
        assert_eq!(backoff(1, 0.0), Duration::from_secs(4));
        assert_eq!(backoff(20, 0.0), Duration::from_secs(300));
        assert_eq!(backoff(20, 1.0), Duration::from_secs(375));
    }

    /// The idle cost, measured: against a local server, an open connection with nothing to say
    /// wakes its thread once per ping (a minute) and uses no measurable processor time between.
    #[test]
    fn an_idle_connection_only_pings() {
        use std::net::TcpListener;
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = l.local_addr().unwrap().port();
        let server = std::thread::spawn(move || {
            let (s, _) = l.accept().unwrap();
            let mut ws = tungstenite::accept(s).unwrap();
            let mut pings = 0;
            while let Ok(m) = ws.read() {
                if m.is_text() && m.to_text().unwrap() == "ping" {
                    pings += 1;
                    ws.send(tungstenite::Message::text("pong")).unwrap();
                }
                if pings == 2 {
                    break;
                }
            }
            pings
        });
        let tcp = std::net::TcpStream::connect(("127.0.0.1", port)).unwrap();
        let every = Duration::from_millis(300);
        tcp.set_read_timeout(Some(every)).unwrap();
        let (mut ws, _) = tungstenite::client(format!("ws://127.0.0.1:{port}/"), tcp).unwrap();
        let (start, cpu) = (Instant::now(), crate::sleep::process_cpu());
        let mut wakes = 0;
        while start.elapsed() < every * 2 + Duration::from_millis(100) {
            match ws.read() {
                Err(tungstenite::Error::Io(e)) if matches!(e.kind(), std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut) => {
                    wakes += 1;
                    ws.send(tungstenite::Message::text("ping")).unwrap();
                }
                _ => {}
            }
        }
        assert_eq!(server.join().unwrap(), 2);
        assert!(wakes <= 3, "woke {wakes} times in two ping periods");
        eprintln!("idle connection: {wakes} wakes, {:?} of processor time for the whole process", crate::sleep::process_cpu() - cpu);
    }
}

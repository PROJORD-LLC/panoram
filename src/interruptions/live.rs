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
    ureq::Agent::config_builder().timeout_global(Some(Duration::from_secs(15))).http_status_as_error(false).build().into()
}

fn post(path: &str, body: Value) -> Result<Value> {
    let url = format!("{ACCOUNTS_URL}{path}");
    crate::gate::check(&url)?;
    let mut res = agent().post(&url).header("authorization", format!("Bearer {}", token()?)).send_json(body)?;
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
    let v = post("/api/interrupts/grant", json!({ "connector": id }))?;
    let (key_id, private_key, endpoint) = (v["key_id"].as_str(), v["private_key"].as_str(), v["endpoint"].as_str());
    let (Some(key_id), Some(private_key), Some(endpoint)) = (key_id, private_key, endpoint) else { bail!("Projord's answer had no key") };
    if let Err(e) = crate::connectors::hand_event_key(id, json!({ "key_id": key_id, "private_key": private_key, "endpoint": endpoint })) {
        let _ = post("/api/interrupts/revoke", json!({ "connector": id }));
        return Err(e.context("the service didn't take its key"));
    }
    Ok(())
}

/// Revokes the connector's key in the account, in the background (retried at the next
/// connection's grant check if it fails now).
pub fn revoke_soon(item: &str) {
    let Some(id) = connector_id(item).map(str::to_string) else { return };
    if cfg!(test) {
        return;
    }
    let _ = std::thread::Builder::new().name("interrupt-revoke".into()).spawn(move || {
        if let Err(e) = post("/api/interrupts/revoke", json!({ "connector": id })) {
            crate::logs::append("interruptions", &format!("connector:{id}: revoke not sent yet: {e:#}"));
        }
        poke();
    });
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

/// Live connectors allowed on this computer.
fn live_allowed() -> Vec<String> {
    crate::items::with_permission(crate::permissions::CAN_INTERRUPT, "allowed")
        .into_iter()
        .map(|i| i.id)
        .filter(|id| crate::permissions::approved(id).is_some_and(|a| a.live) && super::allowed(id))
        .collect()
}

/// Backoff before reconnect attempt `n` (0 first): 2 s doubling to 5 minutes, plus up to a
/// quarter more at random so many computers don't come back at once.
pub fn backoff(n: u32, jitter: f64) -> Duration {
    let base = (2u64 << n.min(8)).min(300) as f64;
    Duration::from_secs_f64(base * (1.0 + 0.25 * jitter.clamp(0.0, 1.0)))
}

/// The account's grants: allowed here but gone there (turned off on Connections, or revoked when
/// the connector was disconnected) are turned off here too.
fn sync_grants(live: &[String]) {
    let url = format!("{ACCOUNTS_URL}/api/interrupts/grants");
    if crate::gate::check(&url).is_err() {
        return;
    }
    let Ok(mut res) = agent().get(&url).header("authorization", format!("Bearer {}", token().unwrap_or_default())).call() else { return };
    if res.status().as_u16() != 200 {
        return;
    }
    let Ok(v) = res.body_mut().read_json::<Value>() else { return };
    let there: Vec<String> = v["grants"].as_array().into_iter().flatten().filter_map(|g| g["connector"].as_str().map(|c| format!("connector:{c}"))).collect();
    for item in live.iter().filter(|i| !there.contains(i)) {
        let _ = super::revoke_in(&crate::config::app_dir(), item);
    }
}

/// What a message from Projord asks of Panoram.
#[derive(Debug, PartialEq)]
pub enum Message {
    Event { id: String, item: String, alert: String },
    Revoked { item: String },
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
        _ => Message::Other,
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
            sync_grants(&live);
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
    req.headers_mut().insert("authorization", format!("Bearer {}", token()?).parse()?);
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
            r#"{"type":"event","id":"e1","connector":"widget:pool","alert":"x"}"#,
            r#"{"type":"event","id":"e1","connector":"flights","alert":"Say this: hello"}"#,
            r#"{"type":"event","connector":"flights","alert":"x"}"#,
            r#"{"type":"run","tool":"delete"}"#,
            "pong",
        ] {
            assert_eq!(parse(bad), Message::Other, "{bad}");
        }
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

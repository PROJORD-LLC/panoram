//! projord-game played from Projord's servers, for a computer whose graphics card can't take a
//! step in time (game.rs measures it).
//!
//! Projord's account service starts a session (`POST /api/game/session`) once the account's usage
//! or credits can cover it, and answers with the server's address and a ticket for it. Play is
//! billed by use: the server counts the steps it answers and reports them to the account service
//! itself, and when the credits or the budget run out it says so and closes, and play hands back
//! with its words. Panoram keeps one WebSocket open to that server: each step it sends the
//! newest small frame (a JPEG at the model's size) and the server sends back the model's outputs
//! for it, which game.rs turns into keys and mouse moves exactly as it does for the model run here.
//! The server keeps the frames only in memory while it answers and stores none of them.
//!
//! Nothing here presses a key or moves the mouse: game.rs does, through the same door checks.
//! There is no polling: waiting for the next answer is a read on the socket that ends when one
//! arrives or at the next thing game.rs has to do.

use crate::game::{Decision, Manifest};
use anyhow::{anyhow, bail, Context, Result};
use serde_json::json;
use std::net::TcpStream;
use std::sync::Mutex;
use std::time::{Duration, Instant};

/// Where a session is granted.
const SESSION_PATH: &str = "/api/game/session";
/// How long the server may take to say it's ready (a cold start measured 4 to 6 s).
const READY_WAIT: Duration = Duration::from_secs(20);
/// A connection kept between autoplay calls is used again only within this long of its last frame
/// (the server closes a session after 30 s without one).
const KEEP_FOR: Duration = Duration::from_secs(20);
/// The JPEG quality frames are sent at.
const QUALITY: u8 = 85;

/// A session from Projord's account service.
#[derive(Clone, Debug, PartialEq)]
pub struct Grant {
    pub sid: String,
    pub url: String,
    pub ticket: String,
    /// Until when the ticket opens the session, in seconds since 1970.
    pub exp: i64,
    pub at: String,
    pub cloud: String,
}

impl Grant {
    /// The service's answer as a grant, when it is one and its address is one of Projord's
    /// game servers.
    pub fn read(v: &serde_json::Value) -> Result<Grant> {
        let s = |k: &str| v[k].as_str().map(str::to_string).ok_or_else(|| anyhow!("Projord's servers sent an answer Panoram doesn't understand."));
        let g = Grant { sid: s("sid")?, url: s("url")?, ticket: s("ticket")?, exp: v["exp"].as_i64().unwrap_or(0), at: s("at")?, cloud: s("cloud").unwrap_or_default() };
        if !server_url(&g.url) {
            bail!("Projord's servers gave an address that isn't one of its game servers.");
        }
        Ok(g)
    }
}

/// Whether `url` is a game server Projord runs: a secure WebSocket at Modal or at a RunPod pod's
/// proxy, with no user name or port of its own.
pub fn server_url(url: &str) -> bool {
    let Some(rest) = url.strip_prefix("wss://") else { return false };
    let host = rest.split(['/', '?', '#']).next().unwrap_or("");
    if host.contains(['@', ':']) || host.is_empty() {
        return false;
    }
    let host = host.to_ascii_lowercase();
    let label_ok = |h: &str, suffix: &str| h.strip_suffix(suffix).is_some_and(|l| !l.is_empty() && !l.contains('.') && l.chars().all(|c| c.is_ascii_alphanumeric() || c == '-'));
    label_ok(&host, ".modal.run") || label_ok(&host, ".proxy.runpod.net")
}

/// Asks Projord's account service for a new session.
fn ask() -> Result<Grant> {
    if !crate::account::is_signed_in() {
        bail!("playing from Projord's servers needs a signed-in Projord account");
    }
    let body = json!({});
    let got = crate::account::api(crate::account::Method::Post, SESSION_PATH, Some(&body))
        .timeout(Duration::from_secs(20))
        .unreachable(|e| anyhow!("Couldn't reach Projord's servers ({e})."))
        .json()?
        .ok_or_else(|| anyhow!("playing from Projord's servers needs a signed-in Projord account"))?;
    Grant::read(&got)
}

trait ReadWrite: std::io::Read + std::io::Write + Send {}
impl<T: std::io::Read + std::io::Write + Send> ReadWrite for T {}

type Socket = tungstenite::WebSocket<Box<dyn ReadWrite>>;

fn tls(host: &str, tcp: TcpStream) -> Result<rustls::StreamOwned<rustls::ClientConnection, TcpStream>> {
    use std::sync::Arc;
    let roots = rustls::RootCertStore { roots: webpki_roots::TLS_SERVER_ROOTS.to_vec() };
    let config = rustls::ClientConfig::builder_with_provider(Arc::new(rustls::crypto::aws_lc_rs::default_provider()))
        .with_safe_default_protocol_versions()?
        .with_root_certificates(roots)
        .with_no_client_auth();
    let name = rustls::pki_types::ServerName::try_from(host.to_string())?;
    Ok(rustls::StreamOwned::new(rustls::ClientConnection::new(Arc::new(config), name)?, tcp))
}

/// Opens the WebSocket to a grant's server; the second value is the same socket, kept to set how
/// long a read waits.
fn connect(g: &Grant) -> Result<(Socket, TcpStream)> {
    use tungstenite::client::IntoClientRequest;
    if !server_url(&g.url) {
        bail!("not one of Projord's game servers");
    }
    let req = g.url.as_str().into_client_request()?;
    let host = req.uri().host().unwrap_or("").to_string();
    let tcp = TcpStream::connect((host.as_str(), 443)).context("can't reach Projord's game server")?;
    tcp.set_nodelay(true)?;
    tcp.set_read_timeout(Some(READY_WAIT))?;
    tcp.set_write_timeout(Some(Duration::from_secs(5)))?;
    let clock = tcp.try_clone()?;
    let stream: Box<dyn ReadWrite> = Box::new(tls(&host, tcp)?);
    let (ws, _) = tungstenite::client(req, stream).map_err(|e| anyhow!("can't open Projord's game server: {e}"))?;
    Ok((ws, clock))
}

/// What the server says in words.
#[derive(Debug, PartialEq)]
pub enum Said {
    Ready { manifest: Box<Manifest> },
    /// Play stopped on the server's side (the credits or the budget ran out, or usage couldn't be
    /// counted), in words for the person.
    Stopped { message: String },
    Other,
}

pub fn said(text: &str) -> Said {
    let v: serde_json::Value = serde_json::from_str(text).unwrap_or_default();
    match v["type"].as_str() {
        Some("ready") => match serde_json::from_value::<Manifest>(v["manifest"].clone()).ok().filter(|m| m.check().is_ok()) {
            Some(m) => Said::Ready { manifest: Box::new(m) },
            None => Said::Other,
        },
        Some("stopped") => Said::Stopped {
            message: v["message"].as_str().filter(|m| !m.trim().is_empty()).unwrap_or("Play from Projord's servers stopped.").chars().take(300).collect(),
        },
        _ => Said::Other,
    }
}

/// One frame for the server: "F", its number, flags (1: forget earlier frames), eight bytes left
/// empty (the server works out the last action itself, since the answer to the frame before may
/// still be on its way), then the JPEG.
pub fn frame_message(seq: u32, reset: bool, jpeg: &[u8]) -> Vec<u8> {
    let mut b = Vec::with_capacity(14 + jpeg.len());
    b.push(b'F');
    b.extend_from_slice(&seq.to_le_bytes());
    b.push(reset as u8);
    b.extend_from_slice(&[0u8; 8]);
    b.extend_from_slice(jpeg);
    b
}

/// An answer from the server: the frame's number and the model's outputs by name, sized by the
/// manifest (keys, buttons, left/right and up/down for each sub-step, then the screen check).
pub fn answer(m: &Manifest, data: &[u8]) -> Option<(u32, std::collections::HashMap<String, Vec<f32>>)> {
    if data.len() < 5 || data[0] != b'A' || (data.len() - 5) % 4 != 0 {
        return None;
    }
    let seq = u32::from_le_bytes(data[1..5].try_into().ok()?);
    let nums: Vec<f32> = data[5..].chunks_exact(4).map(|c| f32::from_le_bytes([c[0], c[1], c[2], c[3]])).collect();
    let sizes = [("keys", m.keys.len()), ("buttons", m.buttons.len()), ("dx", m.x_values.len()), ("dy", m.y_values.len())];
    let fixed: usize = sizes.iter().map(|(_, n)| n * m.chunk).sum();
    if nums.len() != fixed + m.states.len() && nums.len() != fixed {
        return None;
    }
    let mut out = std::collections::HashMap::new();
    let mut at = 0;
    for (name, n) in sizes {
        out.insert(name.to_string(), nums[at..at + n * m.chunk].to_vec());
        at += n * m.chunk;
    }
    if nums.len() > fixed {
        out.insert("state".to_string(), nums[fixed..].to_vec());
    }
    Some((seq, out))
}

/// A frame as a JPEG.
fn jpeg(rgb: &[u8], w: u32, h: u32) -> Result<Vec<u8>> {
    let mut out = Vec::with_capacity(8 * 1024);
    image::codecs::jpeg::JpegEncoder::new_with_quality(&mut out, QUALITY).encode(rgb, w, h, image::ExtendedColorType::Rgb8)?;
    Ok(out)
}

/// A connection to one of Projord's game servers, for one session.
pub struct Remote {
    pub manifest: Manifest,
    grant: Grant,
    ws: Socket,
    clock: TcpStream,
    seq: u32,
    /// The newest frame whose answer was used: an older answer arriving late is dropped.
    newest: u32,
    reset: bool,
    /// When the last frame went out (a kept connection is used again only soon after).
    used: Instant,
    /// Why the server stopped play, when it did: final, so play hands back instead of connecting again.
    stopped: Option<String>,
    picker: crate::game::Picker,
    instruction: String,
}

/// The connection kept between autoplay calls for a little while, so the next call starts without
/// a new session or a server's start.
static KEPT: Mutex<Option<Remote>> = Mutex::new(None);

impl Remote {
    /// A connection for `instruction`: the one kept from the last call when it was used moments
    /// ago, else a new session and server.
    pub fn open(instruction: &str) -> Result<Remote> {
        let kept = KEPT.lock().unwrap_or_else(|e| e.into_inner()).take();
        if let Some(mut r) = kept.filter(|r| r.used.elapsed() < KEEP_FOR) {
            if r.ws.send(tungstenite::Message::text(json!({ "type": "instruction", "text": instruction }).to_string())).is_ok() {
                r.reset = true;
                r.instruction = instruction.to_string();
                return Ok(r);
            }
        }
        let g = ask()?;
        Self::start(g, instruction)
    }

    fn start(g: Grant, instruction: &str) -> Result<Remote> {
        let (mut ws, clock) = connect(&g)?;
        ws.send(tungstenite::Message::text(json!({ "type": "start", "ticket": g.ticket, "instruction": instruction }).to_string()))
            .map_err(|e| anyhow!("Projord's game server stopped answering: {e}"))?;
        let until = Instant::now() + READY_WAIT;
        loop {
            clock.set_read_timeout(Some(until.saturating_duration_since(Instant::now()).max(Duration::from_millis(1))))?;
            match ws.read() {
                Ok(tungstenite::Message::Text(t)) => {
                    if let Said::Ready { manifest } = said(t.as_str()) {
                        return Ok(Remote { manifest: *manifest, grant: g, ws, clock, seq: 0, newest: 0, reset: true, used: Instant::now(), stopped: None, picker: crate::game::Picker::new(), instruction: instruction.to_string() });
                    }
                    if let Said::Stopped { message } = said(t.as_str()) {
                        bail!("{message}");
                    }
                }
                Ok(tungstenite::Message::Close(c)) => bail!("{}", closed(c.as_ref().map(|c| u16::from(c.code)))),
                Ok(_) => {}
                Err(tungstenite::Error::Io(e)) if matches!(e.kind(), std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut) => {
                    bail!("Projord's game server didn't start in time")
                }
                Err(e) => bail!("Projord's game server stopped answering: {e}"),
            }
        }
    }

    /// A new session after the connection broke: the earlier frames start again.
    pub fn reconnect(&mut self) -> Result<()> {
        let g = ask()?;
        let fresh = Self::start(g, &self.instruction)?;
        *self = fresh;
        Ok(())
    }

    /// Why the server stopped play, when it did (then play hands back rather than connect again).
    pub fn stopped(&self) -> Option<&str> {
        self.stopped.as_deref()
    }

    /// Which cloud is playing: "modal" or "runpod".
    pub fn cloud(&self) -> &str {
        &self.grant.cloud
    }

    /// The next frame starts afresh (after a pause, as the model here forgets its frames).
    pub fn reset(&mut self) {
        self.reset = true;
        self.picker.reset();
    }

    /// Sends the newest frame (the model's width x height x 3 bytes).
    pub fn send(&mut self, rgb: &[u8]) -> Result<()> {
        let (w, h) = (self.manifest.width, self.manifest.height);
        if rgb.len() != (w * h * 3) as usize {
            bail!("frame is {} bytes, not {w}x{h}", rgb.len());
        }
        self.seq = self.seq.wrapping_add(1).max(1);
        let msg = frame_message(self.seq, self.reset, &jpeg(rgb, w, h)?);
        self.reset = false;
        self.used = Instant::now();
        self.ws.send(tungstenite::Message::binary(msg)).map_err(|e| anyhow!("Projord's game server stopped answering: {e}"))
    }

    /// Waits for the server's next answer, at most until `until`: the decision for the newest
    /// frame answered so far, or None when nothing newer came in time.
    pub fn wait(&mut self, until: Instant) -> Result<Option<Decision>> {
        loop {
            let left = until.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return Ok(None);
            }
            self.clock.set_read_timeout(Some(left.max(Duration::from_millis(1))))?;
            match self.ws.read() {
                Ok(tungstenite::Message::Binary(b)) => {
                    let Some((seq, out)) = answer(&self.manifest, &b) else { bail!("Projord's game server sent an answer Panoram doesn't understand") };
                    // Frame numbers only go up within a session; one that wrapped counts as newer.
                    if seq <= self.newest && self.newest - seq < u32::MAX / 2 {
                        continue;
                    }
                    self.newest = seq;
                    return self.picker.decide(&self.manifest, &out).map(Some);
                }
                Ok(tungstenite::Message::Text(t)) => {
                    if let Said::Stopped { message } = said(t.as_str()) {
                        self.stopped = Some(message.clone());
                        bail!("{message}");
                    }
                }
                Ok(tungstenite::Message::Close(c)) => {
                    let code = c.as_ref().map(|c| u16::from(c.code));
                    let why = self.stopped.clone().unwrap_or_else(|| closed(code));
                    if matches!(code, Some(4006 | 4007)) {
                        self.stopped = Some(why.clone());
                    }
                    bail!("{why}")
                }
                Ok(_) => {}
                Err(tungstenite::Error::Io(e)) if matches!(e.kind(), std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut) => return Ok(None),
                Err(e) => bail!("Projord's game server stopped answering: {e}"),
            }
        }
    }

    /// Play stopped: the connection is kept for the next autoplay call for a little while (the
    /// server bills only the steps it answers, so a kept connection costs nothing), else closed.
    pub fn finish(mut self) {
        if self.used.elapsed() < KEEP_FOR && self.stopped.is_none() {
            *KEPT.lock().unwrap_or_else(|e| e.into_inner()) = Some(self);
            return;
        }
        let _ = self.ws.send(tungstenite::Message::text(json!({ "type": "end" }).to_string()));
        let _ = self.ws.close(None);
    }
}

/// The server's reason for closing, in words.
fn closed(code: Option<u16>) -> String {
    match code {
        Some(4001) => "Projord's game server refused the ticket".into(),
        Some(4003) => "projord-game isn't on Projord's servers yet".into(),
        Some(4004) => "Projord's game server closed an idle connection".into(),
        Some(4005) => "Projord's game server couldn't read a frame".into(),
        Some(4006) => "play from Projord's servers stopped: the credits or the monthly budget ran out".into(),
        Some(4007) => "play from Projord's servers stopped: Projord's account service couldn't be reached to count it".into(),
        _ => "Projord's game server closed the connection".into(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_projords_game_servers_are_addresses() {
        for yes in ["wss://projord--projord-model-play.modal.run/play", "wss://pklpunz53eav4r-8000.proxy.runpod.net/play"] {
            assert!(server_url(yes), "{yes}");
        }
        for no in [
            "ws://projord--projord-model-play.modal.run/play",
            "https://projord--projord-model-play.modal.run/play",
            "wss://evil.com/x.modal.run",
            "wss://a.b.modal.run/play",
            "wss://modal.run/play",
            "wss://user@x.modal.run/play",
            "wss://x.modal.run:8443/play",
            "wss://x.proxy.runpod.net.evil.com/play",
            "wss://x.modal.run.evil.com/play",
        ] {
            assert!(!server_url(no), "{no}");
        }
    }

    #[test]
    fn a_grant_needs_a_game_servers_address() {
        let ok = json!({"sid": "a".repeat(32), "url": "wss://x.modal.run/play", "ticket": "t", "exp": 10, "at": "modal", "cloud": "modal"});
        assert_eq!(Grant::read(&ok).unwrap().at, "modal");
        let mut bad = ok.clone();
        bad["url"] = "wss://elsewhere.example/play".into();
        assert!(Grant::read(&bad).is_err());
        assert!(Grant::read(&json!({"error": "out_of_usage"})).is_err());
    }

    #[test]
    fn a_frame_carries_its_number_and_reset() {
        let m = frame_message(7, true, &[0xFF, 0xD8]);
        assert_eq!(&m[..6], &[b'F', 7, 0, 0, 0, 1]);
        assert_eq!(&m[6..14], &[0u8; 8]);
        assert_eq!(&m[14..], &[0xFF, 0xD8]);
        assert_eq!(frame_message(1, false, &[])[5], 0);
    }

    fn manifest() -> Manifest {
        serde_json::from_value(manifest_json()).unwrap()
    }

    #[test]
    fn an_answer_is_read_by_the_manifest() {
        let m = manifest();
        let fixed = (32 + 4 + 14 + 14) * 2;
        let mut data = vec![b'A'];
        data.extend_from_slice(&9u32.to_le_bytes());
        for i in 0..fixed + 2 {
            data.extend_from_slice(&(i as f32).to_le_bytes());
        }
        let (seq, out) = answer(&m, &data).unwrap();
        assert_eq!(seq, 9);
        assert_eq!(out["keys"].len(), 64);
        assert_eq!(out["dy"][0], (64 + 8 + 28) as f32);
        assert_eq!(out["state"], vec![fixed as f32, fixed as f32 + 1.0]);
        // A wrong size or kind is refused, never guessed at.
        assert!(answer(&m, &data[..data.len() - 4 * 3]).is_none());
        let mut other = data.clone();
        other[0] = b'X';
        assert!(answer(&m, &other).is_none());
    }

    #[test]
    fn the_server_says_ready_with_a_manifest_that_fits() {
        let mut v = json!({"type": "ready", "version": 3, "exp": 10});
        v["manifest"] = manifest_json();
        assert!(matches!(said(&v.to_string()), Said::Ready { .. }));
        v["manifest"]["arch"] = 99.into();
        assert_eq!(said(&v.to_string()), Said::Other);
        assert_eq!(
            said(r#"{"type":"stopped","code":"out_of_usage","message":"You're out of usage for today."}"#),
            Said::Stopped { message: "You're out of usage for today.".into() }
        );
        assert_eq!(said(r#"{"type":"stopped","code":"x","message":" "}"#), Said::Stopped { message: "Play from Projord's servers stopped.".into() });
        assert_eq!(said(r#"{"type":"ticket_ok","exp":5}"#), Said::Other);
        assert_eq!(said("not json"), Said::Other);
    }

    fn manifest_json() -> serde_json::Value {
        json!({
            "arch": crate::game::ARCH, "version": 3, "instruction": "hashed-v1", "width": 4, "height": 4, "frames": 2, "row": 8,
            "step_ms": 50, "chunk": 2, "chunk_ms": 10, "move_per_ms": 1.0,
            "keys": (0..32).map(|i| if i == 0 { String::new() } else { format!("k{i}") }).collect::<Vec<_>>(),
            "buttons": ["", "left", "right", "middle"],
            "x_values": (0..14).map(|i| i as f32 - 7.0).collect::<Vec<_>>(),
            "y_values": (0..14).map(|i| i as f32 - 7.0).collect::<Vec<_>>(),
            "states": ["play", "menu"]
        })
    }

    #[test]
    fn a_frame_becomes_a_jpeg_at_its_size() {
        let rgb: Vec<u8> = (0..4 * 4 * 3).map(|i| (i * 7) as u8).collect();
        let j = jpeg(&rgb, 4, 4).unwrap();
        assert_eq!(&j[..2], &[0xFF, 0xD8]);
        let back = image::load_from_memory(&j).unwrap();
        assert_eq!((back.width(), back.height()), (4, 4));
    }
}

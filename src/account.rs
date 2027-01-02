//! The Projord account Panoram works through: one account for every Projord product, at Projord's
//! sign-in service accounts.projord.com (design: projord-accounts repo, docs/DESIGN.md).
//!
//! Agreeing to the terms makes a free account for this computer by itself, with no email or
//! password ([`computer_account`]): the computer's own key (computer_key.rs) signs a challenge
//! from the service, and the same key signs in again whenever the session has ended. Someone
//! who already has an account says so, and Pano links this computer to it ([`link_start`]),
//! approved at accounts.projord.com/device; the browser sign-in ([`device_start`]) is the same
//! flow for a service that doesn't offer the link.
//!
//! The refresh token is kept in the system's credential store (Windows Credential Manager, the
//! macOS Keychain, the Secret Service on Linux), never in config.json. The access token lasts 15
//! minutes and is kept in memory only.
//!
//! Projord's AI (projord.rs) is used through it: AI that Projord pays for, counted against the
//! account's usage (a daily and a monthly limit).

use anyhow::{anyhow, Result};
use serde::{Deserialize, Serialize};
use std::sync::Mutex;
use std::time::Duration;

#[cfg(not(feature = "local-servers"))]
pub const ACCOUNTS_URL: &str = "https://accounts.projord.com";
#[cfg(feature = "local-servers")]
pub const ACCOUNTS_URL: &str = crate::local_servers::ACCOUNTS_URL;
/// What the service calls Panoram: its emails then say "Panoram" and sessions record it.
const PRODUCT: &str = "panoram";
/// The credential store entry (vault.rs).
const ENTRY: &str = "projord-account";
/// An access token this close to expiring is refreshed first.
const REFRESH_BEFORE_S: i64 = 60;

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct User {
    pub id: String,
    /// Empty for an account made by this computer, which has no email until one is added.
    #[serde(default, deserialize_with = "text_or_null")]
    pub email: String,
}

fn text_or_null<'de, D: serde::Deserializer<'de>>(d: D) -> std::result::Result<String, D::Error> {
    Ok(Option::<String>::deserialize(d)?.unwrap_or_default())
}

/// What's kept in the credential store.
#[derive(Serialize, Deserialize)]
struct Stored {
    refresh_token: String,
    user: User,
}

/// The session's current access token, in memory only.
struct Access {
    token: String,
    expires_at: i64,
}

/// One lock for the whole session, so two refreshes never race: the second would present a
/// refresh token that has just been replaced.
static SESSION: Mutex<Option<Access>> = Mutex::new(None);

/// Whether someone is signed in on this computer, read from the credential store once and kept
/// in step by signing in and out, so it can be asked every frame (config.rs picks Projord's AI
/// with it). 0: not read yet, 1: no, 2: yes.
static SIGNED_IN: std::sync::atomic::AtomicU8 = std::sync::atomic::AtomicU8::new(0);

fn set_signed_in(on: bool) {
    let was = SIGNED_IN.swap(if on { 2 } else { 1 }, std::sync::atomic::Ordering::Relaxed);
    if was != 0 && (was == 2) != on {
        SYNC.notify();
    }
}

/// Wakes the threads that keep this computer in step with the Projord account
/// (account_settings.rs, connectors/in_account.rs): someone signed in or out here, or a change
/// here should go up now.
pub static SYNC: crate::waits::Signal = crate::waits::Signal::new();

/// Whether someone is signed in on this computer. Cheap after the first call.
pub fn is_signed_in() -> bool {
    match SIGNED_IN.load(std::sync::atomic::Ordering::Relaxed) {
        0 => {
            let on = load().is_some();
            set_signed_in(on);
            on
        }
        n => n == 2,
    }
}

/// An answer from the service that people should see, such as "That email and password don't match."
#[derive(Debug)]
pub struct ApiError {
    pub status: u16,
    pub code: String,
    pub message: String,
    /// The day an account set to be deleted will be (`deletion_scheduled`), as the service gave it.
    pub delete_on: Option<String>,
    /// Seconds to wait before asking again (`renewing`), when the service said.
    pub retry_after: Option<u64>,
}

impl ApiError {
    /// The error in a service answer: `{"error": {"code", "message"}}`, or `{"error": "code"}`.
    /// `fallback` is the message when the answer has none.
    fn from_body(status: u16, body: &serde_json::Value, fallback: &str) -> Self {
        let err = &body["error"];
        ApiError {
            status,
            code: err["code"].as_str().or(err.as_str()).unwrap_or("server_error").to_string(),
            message: err["message"].as_str().unwrap_or(fallback).to_string(),
            delete_on: err["delete_on"].as_str().map(str::to_string),
            retry_after: err["retry_after"].as_u64(),
        }
    }
}

impl std::fmt::Display for ApiError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for ApiError {}

pub enum SignIn {
    Done(User),
    /// Sign-up was never finished: a code was emailed, and the account page finishes it.
    NeedsCode,
}

/// How long a call to the sign-in service may take.
const TIMEOUT: Duration = Duration::from_secs(20);
/// The message of a service error that came with none.
const NO_MESSAGE: &str = "Couldn't reach Projord's sign-in service. Try again in a moment.";

/// The JSON answer, or the service's error with its message.
fn read(mut res: ureq::http::Response<ureq::Body>) -> Result<(u16, serde_json::Value)> {
    let status = res.status().as_u16();
    let body: serde_json::Value = res.body_mut().read_json().unwrap_or_default();
    if (200..300).contains(&status) {
        return Ok((status, body));
    }
    if body["error"]["code"] == "agreement_needed" {
        note_agreement(&body["error"]);
    }
    Err(ApiError::from_body(status, &body, NO_MESSAGE).into())
}

// --- Signed-in calls -------------------------------------------------------------------------------

/// How a signed-in call is sent.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Method {
    Get,
    Post,
    Put,
    Delete,
}

/// One signed-in call to accounts.projord.com, made by [`api`].
pub struct Call<'a> {
    method: Method,
    path: &'a str,
    body: Option<&'a serde_json::Value>,
    timeout: Duration,
    unreachable: fn(&ureq::Error) -> anyhow::Error,
    no_message: &'static str,
}

/// A signed-in call's answer, whatever its status.
pub struct Reply {
    pub status: u16,
    pub text: String,
}

/// A signed-in call to accounts.projord.com: `path` with the Bearer token. Sent with
/// [`Call::json`] (the answer, or an [`ApiError`]) or [`Call::reply`] (the answer as it came).
/// Either one: Ok(None) when nobody is signed in; a sign-in the service refuses (401) is dropped,
/// refreshed and the call sent once more; Projord's usage headers are read for the ring; and an
/// `agreement_needed` refusal (403) is kept for Pano to ask by voice.
pub fn api<'a>(method: Method, path: &'a str, body: Option<&'a serde_json::Value>) -> Call<'a> {
    Call {
        method,
        path,
        body,
        timeout: TIMEOUT,
        unreachable: |e| anyhow!("Couldn't reach Projord's sign-in service ({e})."),
        no_message: NO_MESSAGE,
    }
}

impl Call<'_> {
    /// How long the call may take (20 seconds unless set).
    pub fn timeout(mut self, timeout: Duration) -> Self {
        self.timeout = timeout;
        self
    }

    /// The error when the service can't be reached, from the connection's own error.
    pub fn unreachable(mut self, f: fn(&ureq::Error) -> anyhow::Error) -> Self {
        self.unreachable = f;
        self
    }

    /// The message of a service error that came with none.
    pub fn no_message(mut self, message: &'static str) -> Self {
        self.no_message = message;
        self
    }

    /// The answer as it came, any status. See [`api`].
    pub fn reply(&self) -> Result<Option<Reply>> {
        let url = format!("{ACCOUNTS_URL}{}", self.path);
        crate::gate::check(&url)?;
        let mut refreshed = false;
        loop {
            let Some(token) = access_token()? else { return Ok(None) };
            let auth = format!("Bearer {token}");
            let agent = crate::llm::agent();
            // The exact bytes sent, which the session key's proof covers (session_key.rs).
            let bytes = match (self.method, self.body) {
                (Method::Post | Method::Put, Some(b)) => serde_json::to_vec(b)?,
                _ => Vec::new(),
            };
            let method = match self.method {
                Method::Get => "GET",
                Method::Post => "POST",
                Method::Put => "PUT",
                Method::Delete => "DELETE",
            };
            let proof = crate::session_key::proof(method, &url, &bytes, &token).unwrap_or_default();
            let sent = match self.method {
                Method::Get => crate::llm::timed(agent.get(&url), self.timeout).header("authorization", &auth).header(crate::session_key::HEADER, &proof).call(),
                Method::Delete => crate::llm::timed(agent.delete(&url), self.timeout).header("authorization", &auth).header(crate::session_key::HEADER, &proof).call(),
                Method::Post | Method::Put => {
                    let req = if self.method == Method::Post { agent.post(&url) } else { agent.put(&url) };
                    let req = crate::llm::timed(req, self.timeout).header("authorization", &auth).header(crate::session_key::HEADER, &proof);
                    match self.body {
                        Some(_) => req.header("content-type", "application/json").send(&bytes[..]),
                        None => req.send_empty(),
                    }
                }
            };
            let mut res = sent.map_err(|e| (self.unreachable)(&e))?;
            let status = res.status().as_u16();
            let header = |name: &str| res.headers().get(name).and_then(|h| h.to_str().ok()).map(str::to_string);
            crate::projord::read_headers(header("x-projord-usage-left").as_deref(), header("x-projord-usage-resets").as_deref());
            let text = res.body_mut().read_to_string().unwrap_or_default();
            if status == 401 {
                // Expired early, or the session changed: refreshed once.
                drop_access_token();
                if !refreshed {
                    refreshed = true;
                    continue;
                }
            }
            if status == 403 {
                note_agreement_body(&text);
            }
            return Ok(Some(Reply { status, text }));
        }
    }

    /// The JSON answer, or the service's refusal as an [`ApiError`]. See [`api`].
    pub fn json(&self) -> Result<Option<serde_json::Value>> {
        let Some(r) = self.reply()? else { return Ok(None) };
        let body: serde_json::Value = serde_json::from_str(&r.text).unwrap_or_default();
        if (200..300).contains(&r.status) {
            return Ok(Some(body));
        }
        Err(ApiError::from_body(r.status, &body, self.no_message).into())
    }
}

fn post(path: &str, body: serde_json::Value) -> Result<(u16, serde_json::Value)> {
    post_as(path, body, None)
}

/// [`post`], with the session key's proof over `proven` (the refresh token) when the session is
/// bound to this run's key (session_key.rs).
fn post_as(path: &str, mut body: serde_json::Value, proven: Option<&str>) -> Result<(u16, serde_json::Value)> {
    #[cfg(test)]
    if let Some(answer) = fake::answer(path, &body) {
        return answer;
    }
    let url = format!("{ACCOUNTS_URL}{path}");
    crate::gate::check(&url)?;
    body["product"] = PRODUCT.into();
    let bytes = serde_json::to_vec(&body)?;
    let proof = proven.and_then(|t| crate::session_key::proof("POST", &url, &bytes, t)).unwrap_or_default();
    let res = crate::llm::timed(crate::llm::agent().post(url), TIMEOUT)
        .header("content-type", "application/json")
        .header(crate::session_key::HEADER, &proof)
        .send(&bytes[..])
        .map_err(|e| anyhow!("Couldn't reach Projord's sign-in service ({e}). Check your connection and try again."))?;
    read(res)
}

/// [`post`] signed with this computer's key ([`signed`]), which binds the session to this run's
/// session key. A service that refuses the key's signature over it (from before session keys) is
/// asked again without one, and not offered one again this run.
fn post_signed(path: &str, body: serde_json::Value) -> Result<(u16, serde_json::Value)> {
    let sent = signed(body.clone())?;
    let offered = sent.get("session_key").is_some();
    match post(path, sent) {
        Err(e) if offered && e.downcast_ref::<ApiError>().is_some_and(|a| matches!(a.code.as_str(), "bad_signature" | "session_key_invalid")) => {
            crate::session_key::decline();
            post(path, signed(body)?)
        }
        r => r,
    }
}

fn load() -> Option<Stored> {
    let text = crate::vault::get(ENTRY).ok()??;
    serde_json::from_str(&text).ok()
}

fn store(s: &Stored) -> Result<()> {
    crate::vault::set(ENTRY, &serde_json::to_string(s)?).map_err(|e| anyhow!("Couldn't save the sign-in in this computer's credential store: {e}"))
}

fn forget() {
    let _ = crate::vault::delete(ENTRY);
    crate::session_key::unbind();
    set_signed_in(false);
}

/// Keeps a session the service just started or refreshed.
fn keep(session: &serde_json::Value, access: &mut Option<Access>) -> Result<User> {
    let user: User = serde_json::from_value(session["user"].clone())
        .or_else(|_| load().map(|s| s.user).ok_or(()))
        .map_err(|_| anyhow!("Projord's sign-in service sent an answer Panoram doesn't understand."))?;
    let refresh_token = session["refresh_token"].as_str().unwrap_or_default().to_string();
    let token = session["access_token"].as_str().unwrap_or_default().to_string();
    if refresh_token.is_empty() || token.is_empty() {
        return Err(anyhow!("Projord's sign-in service sent an answer Panoram doesn't understand."));
    }
    let expires_at = session["expires_at"].as_i64().unwrap_or_else(|| crate::now::secs() + session["expires_in"].as_i64().unwrap_or(0));
    crate::session_key::note_session(session);
    let last = load().map(|s| s.user.id);
    store(&Stored { refresh_token, user: user.clone() })?;
    crate::one_account::signed_in_as(&user.id, last.as_deref());
    set_signed_in(true);
    // Signed in to an active account: nothing waits to be deleted here any more.
    set_deleting(None);
    match session.get("agreement_needed").filter(|a| a.is_object()) {
        Some(a) => note_agreement(a),
        None => set_agreement(None),
    }
    *access = Some(Access { token, expires_at });
    Ok(user)
}

fn lock() -> std::sync::MutexGuard<'static, Option<Access>> {
    SESSION.lock().unwrap_or_else(|e| e.into_inner())
}

/// Who is signed in on this computer, without asking the service. None when nobody is.
pub fn signed_in() -> Option<User> {
    load().map(|s| s.user)
}

pub fn sign_in(email: &str, password: &str) -> Result<SignIn> {
    agreement_first()?;
    let mut access = lock();
    let (status, body) = post("/api/sign-in", serde_json::json!({ "email": email.trim(), "password": password }))?;
    if status == 202 || body["needs_code"].as_bool() == Some(true) {
        return Ok(SignIn::NeedsCode);
    }
    let user = keep(&body, &mut access)?;
    set_signed_out_by_choice(false);
    Ok(SignIn::Done(user))
}

/// Signing in while the agreement to the terms waits to be sent: it's sent first (gate.rs).
fn agreement_first() -> Result<()> {
    use crate::agreement::Outcome;
    match crate::agreement::confirm_first() {
        Ok(()) => Ok(()),
        Err(Outcome::Offline) => Err(anyhow!("Signing in needs the internet. Connect, then try again.")),
        Err(Outcome::ProjordDown) => Err(anyhow!("Projord's servers aren't answering. Try again in a moment.")),
        Err(_) => Err(anyhow!("Your agreement to the terms needs to be given again before you sign in.")),
    }
}

// --- Agreeing again --------------------------------------------------------------------------------
//
// When projord.com's Terms of Service or Privacy Policy change in a way that matters, every
// account is asked to agree again (projord-accounts docs/DESIGN.md, "Agreeing again"). The
// service says so with `agreement_needed`: a 403 from signing in and from its signed-in routes
// (Projord's AI among them), and a field in a refresh or `/api/me`. Panoram keeps the newest
// ask here; Pano asks by voice (engine.rs `agree_again_by_voice`), and Projord's AI isn't used until
// it's agreed.

/// One page to agree to.
#[derive(Debug, Clone, PartialEq)]
pub struct Document {
    pub id: String,
    pub name: String,
    pub url: String,
    pub version: String,
}

/// What Projord asks to be agreed to.
#[derive(Debug, Clone, PartialEq)]
pub struct Agreement {
    pub documents: Vec<Document>,
    pub agree_url: Option<String>,
}

static AGREEMENT: Mutex<Option<Agreement>> = Mutex::new(None);

fn set_agreement(a: Option<Agreement>) {
    if let Ok(mut g) = AGREEMENT.lock() {
        *g = a;
    }
}

/// Reads an `agreement_needed` answer. Only Projord's own pages count as links.
pub fn parse_agreement(v: &serde_json::Value) -> Option<Agreement> {
    let ours = |u: &str| u.starts_with("https://projord.com/") || u.starts_with(&format!("{ACCOUNTS_URL}/")); // gate: compares an address
    let documents: Vec<Document> = v["documents"]
        .as_array()?
        .iter()
        .filter_map(|d| {
            let url = d["url"].as_str().filter(|u| ours(u))?.to_string();
            Some(Document {
                id: d["id"].as_str()?.to_string(),
                name: d["name"].as_str().unwrap_or("the terms").to_string(),
                version: match &d["version"] {
                    serde_json::Value::String(s) => s.clone(),
                    serde_json::Value::Number(n) => n.to_string(),
                    _ => return None,
                },
                url,
            })
        })
        .collect();
    if documents.is_empty() {
        return None;
    }
    Some(Agreement { documents, agree_url: v["agree_url"].as_str().filter(|u| ours(u)).map(str::to_string) })
}

fn note_agreement(v: &serde_json::Value) {
    if let Some(a) = parse_agreement(v) {
        set_agreement(Some(a));
    }
}

/// What Projord is waiting for the person to agree to, if anything.
pub fn agreement_needed() -> Option<Agreement> {
    AGREEMENT.lock().ok().and_then(|g| g.clone())
}

/// Whether an error is Projord asking to agree again first.
pub fn is_agreement_needed(e: &anyhow::Error) -> bool {
    e.chain().any(|c| c.downcast_ref::<ApiError>().is_some_and(|a| a.code == "agreement_needed") || c.is::<NeedsAgreement>())
}

/// Projord's AI refused a request until the updated terms are agreed to.
#[derive(Debug)]
pub struct NeedsAgreement;

impl std::fmt::Display for NeedsAgreement {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Projord has updated its terms, and they need agreeing to first.")
    }
}

impl std::error::Error for NeedsAgreement {}

/// Notes an `agreement_needed` in an answer's raw body (Projord's AI relay). True when it was one.
pub fn note_agreement_body(text: &str) -> bool {
    let Ok(v) = serde_json::from_str::<serde_json::Value>(text) else { return false };
    if v["error"]["code"] != "agreement_needed" {
        return false;
    }
    note_agreement(&v["error"]);
    true
}

/// How agreeing went.
#[derive(Debug, PartialEq)]
pub enum Accepted {
    Yes,
    /// The pages changed again since they were shown: these are the new ones, to show instead.
    Changed(Agreement),
}

fn versions(a: &Agreement) -> serde_json::Value {
    serde_json::Value::Object(a.documents.iter().map(|d| (d.id.clone(), serde_json::Value::from(d.version.clone()))).collect())
}

/// Agrees to the pages as shown: `POST /api/agreements/accept` with their versions, signed in
/// with the Bearer token or, mid browser sign-in, its device code.
pub fn accept_agreement(a: &Agreement, signing_in: Option<&DeviceSignIn>) -> Result<Accepted> {
    let mut body = serde_json::json!({ "versions": versions(a), "product": PRODUCT });
    let answer = match signing_in {
        Some(d) => {
            body["device_code"] = d.device_code.clone().into();
            let url = format!("{ACCOUNTS_URL}/api/agreements/accept");
            crate::gate::check(&url)?;
            let res = crate::llm::timed(crate::llm::agent().post(url), TIMEOUT).send_json(&body).map_err(|e| anyhow!("Couldn't reach Projord's sign-in service ({e})."))?;
            read(res).map(|_| ())
        }
        None => api(Method::Post, "/api/agreements/accept", Some(&body))
            .json()
            .and_then(|v| v.map(|_| ()).ok_or_else(|| anyhow!("You're no longer signed in to your Projord account."))),
    };
    match answer {
        Ok(_) => {
            set_agreement(None);
            Ok(Accepted::Yes)
        }
        Err(e) if e.downcast_ref::<ApiError>().is_some_and(|x| x.status == 409) => {
            Ok(Accepted::Changed(agreement_needed().filter(|n| n != a).ok_or(e)?))
        }
        Err(e) => Err(e),
    }
}

// --- Signing in in the browser (by voice) ---------------------------------------------------------
//
// "Sign in to Projord" opens accounts.projord.com in the browser, where the person signs in (or
// makes an account) and approves Panoram, checking the page shows the same short code Pano says.
// Panoram meanwhile asks the service, every few seconds, with a long device code that never leaves
// this computer, until the account comes back (the device sign-in of RFC 8628). Nothing comes back
// through a panoram:// link (they carry nothing, link.rs), and the page's address holds only the
// short code, which can't sign anyone in on its own.

/// A browser sign-in in progress.
#[derive(Debug, Clone, PartialEq)]
pub struct DeviceSignIn {
    /// Kept on this computer; sent only to accounts.projord.com to collect the sign-in. For a
    /// link ([`link_start`]), the link's id.
    device_code: String,
    /// Linking this computer's key to the account ([`link_start`]), not a browser sign-in.
    link: bool,
    /// The short code the page shows, such as "WDJB-MJHT".
    pub user_code: String,
    /// The page to open: always on accounts.projord.com.
    pub verify_url: String,
    /// How long to wait between asks.
    pub interval: Duration,
    /// How long the code lasts.
    pub expires_in: Duration,
}

/// Where a browser sign-in is.
#[derive(Debug, PartialEq)]
pub enum DevicePoll {
    /// Not approved yet.
    Pending,
    /// Asked too often: wait longer between asks.
    SlowDown,
    Done(User),
    /// The code ran out before it was approved.
    Expired,
    /// Turned down on the page.
    Denied,
    /// Signed in, but Projord's updated terms must be agreed to first ([`accept_agreement`]
    /// with this sign-in, then ask again).
    AgreementNeeded(Agreement),
}

fn parse_device_start(v: &serde_json::Value) -> Option<DeviceSignIn> {
    let verify_url = v["verify_url"].as_str()?.to_string();
    // Only ever opens Projord's own sign-in page.
    if !verify_url.starts_with(&format!("{ACCOUNTS_URL}/")) { // gate: compares an address
        return None;
    }
    Some(DeviceSignIn {
        device_code: v["device_code"].as_str().filter(|c| c.len() >= 20)?.to_string(),
        link: false,
        user_code: v["user_code"].as_str().filter(|c| !c.is_empty())?.to_string(),
        verify_url,
        interval: Duration::from_secs(v["interval"].as_u64().unwrap_or(5).clamp(2, 30)),
        expires_in: Duration::from_secs(v["expires_in"].as_u64().unwrap_or(600).clamp(60, 1800)),
    })
}

/// Starts a browser sign-in: `POST /api/device/start`, saying which system this is, so the
/// sign-in page opened on this computer approves it without asking to compare codes (the
/// accounts service's worker/device-place.js). The same on every system.
pub fn device_start() -> Result<DeviceSignIn> {
    let (_, body) = post("/api/device/start", serde_json::json!({ "platform": platform() }))?;
    parse_device_start(&body).ok_or_else(|| anyhow!("Projord's sign-in service sent an answer Panoram doesn't understand."))
}

/// This system as the accounts service names it.
fn platform() -> &'static str {
    match std::env::consts::OS {
        "windows" => "windows",
        "macos" => "macos",
        _ => "linux",
    }
}

/// Asks whether the browser sign-in or the link was approved: `POST /api/device/token`, or
/// `/api/computer/link/finish` signed with this computer's key. When it was, the account replaces
/// the one on this computer (which is signed out), and is kept as `sign_in` keeps one. For a link,
/// the account this computer made joins the other: its plan, credits and records move there.
pub fn device_poll(d: &DeviceSignIn) -> Result<DevicePoll> {
    let answer = if d.link {
        post_signed("/api/computer/link/finish", serde_json::json!({ "link_id": d.device_code }))
    } else {
        post("/api/device/token", serde_json::json!({ "device_code": d.device_code }))
    };
    match answer {
        Ok((_, body)) => {
            let before = load();
            let user = keep(&body, &mut lock())?;
            set_signed_out_by_choice(false);
            // The account this computer had is signed out here (it stays on Projord's side).
            if let Some(old) = before.filter(|o| o.user.id != user.id) {
                let _ = post("/api/sign-out", serde_json::json!({ "refresh_token": old.refresh_token }));
            }
            Ok(DevicePoll::Done(user))
        }
        Err(e) => match e.downcast_ref::<ApiError>().map(|a| a.code.as_str()) {
            Some("authorization_pending") => Ok(DevicePoll::Pending),
            Some("slow_down") => Ok(DevicePoll::SlowDown),
            Some("expired_token") => Ok(DevicePoll::Expired),
            Some("access_denied") => Ok(DevicePoll::Denied),
            Some("agreement_needed") => agreement_needed().map(DevicePoll::AgreementNeeded).ok_or(e),
            _ => Err(e),
        },
    }
}

/// A current access token for Projord's services, refreshing it when it's about to run out.
/// Ok(None) when nobody is signed in, or the session ended (signed out elsewhere, password
/// changed, or 60 days unused); the sign-in on this computer is then forgotten.
///
/// With no session, this computer's key makes or signs in to its account first
/// ([`computer_account`]), unless the person signed out: so an account set up offline is made on
/// the first request after the connection is back, and a session that ended opens again.
pub fn access_token() -> Result<Option<String>> {
    #[cfg(test)]
    if let Some(t) = TEST_TOKEN.with(|t| t.borrow().clone()) {
        return Ok(Some(t));
    }
    if let Some(token) = session_token()? {
        return Ok(Some(token));
    }
    if signed_out_by_choice() || deletion_pending() || !may_try_computer() {
        return Ok(None);
    }
    match computer_account() {
        Ready::Made | Ready::SignedIn => session_token(),
        _ => Ok(None),
    }
}

/// The session's token, refreshed when it's about to run out. Ok(None) when there's no session.
fn session_token() -> Result<Option<String>> {
    let mut access = lock();
    if let Some(a) = access.as_ref() {
        if a.expires_at - crate::now::secs() > REFRESH_BEFORE_S {
            return Ok(Some(a.token.clone()));
        }
    }
    let Some(stored) = load() else {
        *access = None;
        return Ok(None);
    };
    match refresh(&stored.refresh_token) {
        Ok((_, body)) => {
            keep(&body, &mut access)?;
            Ok(access.as_ref().map(|a| a.token.clone()))
        }
        Err(e) if e.downcast_ref::<ApiError>().is_some_and(|a| a.status == 401) => {
            forget();
            *access = None;
            Ok(None)
        }
        Err(e) => Err(e),
    }
}

/// `POST /api/refresh`. Bound to this run's session key: with its proof. Not bound yet (Panoram
/// just started, or the service binds keys only now): this computer's key binds the session to
/// this run's key as it refreshes, once a run. Projord refusing that (a service from before session
/// keys, or the key isn't on this account) leaves the session as it is.
fn refresh(refresh_token: &str) -> Result<(u16, serde_json::Value)> {
    let body = serde_json::json!({ "refresh_token": refresh_token });
    let needs_key = |e: &anyhow::Error| e.downcast_ref::<ApiError>().is_some_and(|a| a.code == "session_key_needed");
    if crate::session_key::bound() {
        match post_as("/api/refresh", body.clone(), Some(refresh_token)) {
            // Bound to another key meanwhile: bound again below.
            Err(e) if needs_key(&e) => crate::session_key::unbind(),
            r => return r,
        }
    }
    if crate::session_key::to_offer().is_some() && key_exists() {
        match post_signed("/api/refresh", body.clone()) {
            Err(e) if needs_key(&e) => crate::session_key::decline(),
            // Signing failed here (the key store), or the service didn't answer: as before.
            Err(e) if e.downcast_ref::<ApiError>().is_none() && !offline(&e) => {
                crate::logs::append("account", &format!("couldn't bind the session to this computer: {e}"));
            }
            Ok((status, b)) => {
                // Refreshed but not bound (a service from before session keys): not asked again this run.
                if b["session_key_bound"].as_bool() != Some(true) {
                    crate::session_key::decline();
                }
                return Ok((status, b));
            }
            r => return r,
        }
    }
    post("/api/refresh", body)
}

// --- The computer's own account ---------------------------------------------------------------------
//
// Agreeing to the terms makes the account: this computer's key (computer_key.rs) signs a challenge
// from the service, and the service makes a free account that the key signs in to from then on. Only
// the public key and signatures leave the computer. The agreement's id, and the training
// agreement's when the person joined the Training Program, go with it, so the account holds them.

/// How making or signing in to this computer's account went.
#[derive(Debug)]
pub enum Ready {
    /// A new account was made for this computer.
    Made,
    /// The download came with the person's own account (one_account.rs), and this computer is on it.
    Yours(User),
    /// This computer's account (or the one linked to it) is signed in.
    SignedIn,
    /// No connection, or Projord didn't answer: tried again on the next request that needs it.
    Offline,
    /// The service has made as many accounts from this connection as it allows for now.
    TooMany,
    /// The terms aren't agreed to on this computer yet.
    NotAgreed,
    /// This computer's account is set to be deleted ([`deletion_pending`]): no new account is made
    /// until the person keeps it ([`keep_computer_account`]) or its 30 days are over.
    Deleting,
    Failed(anyhow::Error),
}

/// When the last automatic try failed, so requests made while offline don't each wait for it.
static LAST_TRY: Mutex<Option<std::time::Instant>> = Mutex::new(None);
const RETRY_AFTER: Duration = Duration::from_secs(30);

fn may_try_computer() -> bool {
    LAST_TRY.lock().map(|t| t.is_none_or(|t| t.elapsed() >= RETRY_AFTER)).unwrap_or(true)
}

/// A fresh challenge from the service, with this computer's public key and its signature over it,
/// added to `body`.
fn signed(mut body: serde_json::Value) -> Result<serde_json::Value> {
    let (_, c) = post("/api/computer/challenge", serde_json::json!({}))?;
    let challenge = c["challenge"].as_str().filter(|c| !c.is_empty()).ok_or_else(|| anyhow!("Projord's sign-in service sent an answer Panoram doesn't understand."))?;
    // This run's session key goes with the challenge, so the session is bound to it (session_key.rs).
    let session_key = crate::session_key::to_offer();
    let text = match &session_key {
        Some(k) => crate::session_key::bound_challenge(challenge, k),
        None => challenge.to_string(),
    };
    if let Some(k) = session_key {
        body["session_key"] = k.into();
    }
    // Tests don't touch this computer's real key (the TPM on Windows).
    #[cfg(test)]
    if fake::on() {
        let _ = &text;
        body["public_key"] = "test-key".into();
        body["signature"] = format!("signed:{challenge}").into();
        body["challenge"] = challenge.into();
        return Ok(body);
    }
    body["public_key"] = crate::computer_key::public_key()?.into();
    body["signature"] = crate::computer_key::sign(&text)?.into();
    body["challenge"] = challenge.into();
    Ok(body)
}

/// The agreement ids the account holds: Panoram's terms, and the Training Program's when joined.
fn agreement_ids(body: &mut serde_json::Value) {
    let terms = crate::agreement::record_id().map(|id| (id, crate::config::Config::load().accepted_terms));
    let training = crate::tester::agreement_id().zip(crate::tester::agreed_terms());
    with_agreements(body, terms, training);
}

/// Puts each agreement's id in `body` with the version it was for: Projord refuses an id sent
/// without its version (worker/computer.js `agreementsOf`), and setup's account then wasn't made
/// (owner's log, Dec 25, 2026).
fn with_agreements(body: &mut serde_json::Value, terms: Option<(String, u32)>, training: Option<(String, u32)>) {
    if let Some((id, version)) = terms {
        body["agreement_id"] = id.into();
        body["terms_version"] = version.into();
    }
    if let Some((id, version)) = training {
        body["training_agreement_id"] = id.into();
        body["training_terms_version"] = version.into();
    }
}

/// Whether an error is the connection or the service being down, as opposed to an answer.
fn offline(e: &anyhow::Error) -> bool {
    match e.downcast_ref::<ApiError>() {
        Some(a) => a.status >= 500 || a.status == 408,
        None => e.to_string().starts_with("Couldn't reach Projord's sign-in service"),
    }
}

/// Signs in to this computer's account with its key, or makes the account when there's none
/// yet: `POST /api/computer/signin`, else `/api/computer/account`. A key Projord doesn't know is
/// replaced. Already signed in: that account.
pub fn computer_account() -> Ready {
    // One at a time, so two requests never make two accounts.
    static MAKING: Mutex<()> = Mutex::new(());
    let _one = MAKING.lock().unwrap_or_else(|e| e.into_inner());
    if signed_in().is_some() {
        return Ready::SignedIn;
    }
    if deletion_pending() {
        return Ready::Deleting;
    }
    if !crate::config::Config::load().terms_accepted() {
        return Ready::NotAgreed;
    }
    let ready = computer_account_now();
    if let Ok(mut t) = LAST_TRY.lock() {
        *t = match ready {
            Ready::Made | Ready::Yours(_) | Ready::SignedIn => None,
            _ => Some(std::time::Instant::now()),
        };
    }
    match &ready {
        Ready::Made | Ready::Yours(_) | Ready::SignedIn => {
            crate::logs::append("account", &format!("signed in with this computer's key, kept in {}", crate::computer_key::store_kind().unwrap_or("no store")));
            set_signed_out_by_choice(false);
            WAITING.set(false);
        }
        Ready::Offline | Ready::TooMany => WAITING.set(true),
        Ready::Failed(e) => {
            WAITING.set(true);
            crate::logs::append("account", &format!("this computer's account: {e}"));
        }
        Ready::NotAgreed => {}
        Ready::Deleting => WAITING.set(false),
    }
    ready
}

fn computer_account_now() -> Ready {
    let fail = |e: anyhow::Error| {
        if offline(&e) {
            Ready::Offline
        } else {
            Ready::Failed(e)
        }
    };
    // The agreement goes to Projord first, so the account can name it.
    if let Err(crate::agreement::Outcome::Offline | crate::agreement::Outcome::ProjordDown) = crate::agreement::confirm_first() {
        return Ready::Offline;
    }
    if key_exists() {
        let mut body = serde_json::json!({});
        agreement_ids(&mut body);
        match post_signed("/api/computer/signin", body) {
            Ok((_, body)) => {
                if let Err(e) = keep(&body, &mut lock()) {
                    return Ready::Failed(e);
                }
                return match crate::one_account::claim_download() {
                    crate::one_account::Claimed::Joined(user) => Ready::Yours(user),
                    _ => Ready::SignedIn,
                };
            }
            Err(e) if e.downcast_ref::<ApiError>().is_some_and(|a| a.status == 404) => crate::computer_key::delete(),
            // Set to be deleted (by voice here, or from another of its computers): kept that way,
            // with no new account in its place, until the person keeps it.
            Err(e) if e.downcast_ref::<ApiError>().is_some_and(|a| a.code == "deletion_scheduled") => {
                set_deleting(Some(e.downcast_ref::<ApiError>().and_then(|a| a.delete_on.clone()).unwrap_or_default().as_str()));
                return Ready::Deleting;
            }
            Err(e) => return fail(e),
        }
    }
    // Downloaded while signed in: that account is held for this computer, and none is made.
    crate::one_account::claim_download();
    let mut body = serde_json::json!({ "platform": platform(), "terms_version": crate::config::TERMS_VERSION });
    agreement_ids(&mut body);
    match post_signed("/api/computer/account", body) {
        Ok((_, body)) => match keep(&body, &mut lock()) {
            Ok(user) if body["joined"].as_bool() == Some(true) => Ready::Yours(user),
            Ok(_) => Ready::Made,
            Err(e) => Ready::Failed(e),
        },
        Err(e) if e.downcast_ref::<ApiError>().is_some_and(|a| a.status == 429) => Ready::TooMany,
        Err(e) => fail(e),
    }
}

/// Gives the signed-in account the agreements it holds (after joining the Training Program): a
/// sign-in with this computer's key that carries their ids. Kept only when the key signs in to the
/// same account.
pub fn note_agreements() {
    let Some(before) = load() else { return };
    if !crate::computer_key::exists() {
        return;
    }
    let mut body = serde_json::json!({});
    agreement_ids(&mut body);
    match post_signed("/api/computer/signin", body) {
        Ok((_, b)) if b["user"]["id"].as_str() == Some(before.user.id.as_str()) => {
            let _ = keep(&b, &mut lock());
        }
        Ok(_) => {}
        Err(e) => crate::logs::append("account", &format!("couldn't give the account its agreements: {e}")),
    }
}

/// Uses a code that puts this computer on the person's account (one_account.rs): `POST
/// /api/computer/claim`, signed with this computer's key. Signed in there, or None when there's no
/// account here yet and that one is held for the account step.
pub(crate) fn claim(code: &str) -> Result<Option<User>> {
    let (_, body) = post_signed("/api/computer/claim", serde_json::json!({ "code": code, "platform": platform() }))?;
    if body["held"].as_bool() == Some(true) {
        return Ok(None);
    }
    // Joining ended the old account's sessions, so there's none to sign out of.
    let user = keep(&body, &mut lock())?;
    set_signed_out_by_choice(false);
    Ok(Some(user))
}

/// Joins the account this computer made to the one signed in here, when they differ: someone who
/// signed in before accounts joined by themselves has a plan or credits left on the old one. The
/// key proves the old account and the session the new one. Once a launch, off the main thread; an
/// account with an email keeps itself.
pub fn join_this_computer() {
    static TRIED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
    let Some(before) = load().filter(|s| !s.user.email.is_empty()) else { return };
    if !crate::computer_key::exists() || TRIED.swap(true, std::sync::atomic::Ordering::SeqCst) {
        return;
    }
    join_now(&before);
}

fn join_now(before: &Stored) {
    let joined = signed(serde_json::json!({})).and_then(|body| api(Method::Post, "/api/computer/join", Some(&body)).json());
    match joined {
        Ok(Some(b)) if b["user"]["id"].as_str() == Some(before.user.id.as_str()) => {
            let old = load();
            if keep(&b, &mut lock()).is_ok() {
                // The session it replaces ends here.
                if let Some(old) = old {
                    let _ = post("/api/sign-out", serde_json::json!({ "refresh_token": old.refresh_token }));
                }
            }
        }
        Ok(_) => {}
        // A key Projord doesn't know has no account to join.
        Err(e) if e.downcast_ref::<ApiError>().is_some_and(|a| a.status == 404) => {}
        Err(e) => crate::logs::append("account", &format!("this computer's own account wasn't joined: {e}")),
    }
}

/// `page` on accounts.projord.com, opened already signed in to this computer's account: a link
/// that works once, for a minute, on this computer (`POST /api/web-link`). The plain address when
/// nobody is signed in or Projord doesn't answer. When the browser is on the person's own account
/// instead, this computer joins that one (one_account.rs `return_port`). Talks to Projord: call it
/// off the main thread.
pub fn web_page(page: &str) -> String {
    let path = page.strip_prefix(ACCOUNTS_URL).unwrap_or("/account"); // gate: reads an address
    let link = api(Method::Post, "/api/web-link", Some(&serde_json::json!({ "platform": platform(), "to": path, "port": crate::one_account::return_port(page) }))).timeout(Duration::from_secs(6)).json();
    match link {
        Ok(Some(v)) => v["url"].as_str().filter(|u| u.starts_with(&format!("{ACCOUNTS_URL}/open#"))).unwrap_or(page).to_string(), // gate: compares an address
        _ => page.to_string(),
    }
}

/// A computer waiting to be added to an account, asked for from this internet connection.
#[derive(Debug, Clone, PartialEq)]
pub struct Waiting {
    /// The code it shows, such as "WDJB-MJHT".
    pub user_code: String,
    pub system: &'static str,
}

/// The computers waiting nearby, newest first. Ok(None) when nobody is signed in here.
pub fn computers_waiting() -> Result<Option<Vec<Waiting>>> {
    let Some(v) = api(Method::Get, "/api/device/nearby", None).json()? else { return Ok(None) };
    let list = v["computers"].as_array().cloned().unwrap_or_default();
    Ok(Some(list.iter().filter_map(|c| {
        let user_code = c["user_code"].as_str().filter(|c| c.len() <= 12 && c.chars().all(|c| c.is_ascii_alphanumeric() || c == '-'))?.to_string();
        let system = match c["platform"].as_str()? {
            "windows" => "Windows",
            "macos" => "Mac",
            "linux" => "Linux",
            _ => return None,
        };
        Some(Waiting { user_code, system })
    }).collect()))
}

/// Adds a waiting computer to the account signed in here, after the person's spoken yes
/// (care.rs `add_computer`).
pub fn approve_computer(w: &Waiting) -> Result<()> {
    api(Method::Post, "/api/device/approve", Some(&serde_json::json!({ "user_code": w.user_code }))).json()?.map(|_| ()).ok_or_else(|| anyhow!(NO_MESSAGE))
}

/// Starts linking this computer to an account the person already has: `POST
/// /api/computer/link/start`, signed with this computer's key. The person approves it at the page
/// it names (accounts.projord.com/device); [`device_poll`] then finishes it.
pub fn link_start() -> Result<DeviceSignIn> {
    let (_, v) = post_signed("/api/computer/link/start", serde_json::json!({ "platform": platform() }))?;
    parse_link_start(&v).ok_or_else(|| anyhow!("Projord's sign-in service sent an answer Panoram doesn't understand."))
}

fn parse_link_start(v: &serde_json::Value) -> Option<DeviceSignIn> {
    let verify_url = v["verify_url"].as_str()?.to_string();
    if !verify_url.starts_with(&format!("{ACCOUNTS_URL}/")) { // gate: compares an address
        return None;
    }
    Some(DeviceSignIn {
        device_code: v["link_id"].as_str().filter(|c| !c.is_empty())?.to_string(),
        link: true,
        user_code: v["user_code"].as_str().filter(|c| !c.is_empty())?.to_string(),
        verify_url,
        interval: Duration::from_secs(v["interval"].as_u64().unwrap_or(5).clamp(2, 30)),
        expires_in: Duration::from_secs(v["expires_in"].as_u64().unwrap_or(600).clamp(60, 1800)),
    })
}

/// A file in Panoram's folder that marks a state across restarts, read once and kept in step.
struct Marker {
    file: &'static str,
    /// 0: not read yet, 1: no, 2: yes.
    on: std::sync::atomic::AtomicU8,
}

impl Marker {
    const fn new(file: &'static str) -> Self {
        Marker { file, on: std::sync::atomic::AtomicU8::new(0) }
    }

    fn get(&self) -> bool {
        match self.on.load(std::sync::atomic::Ordering::Relaxed) {
            0 => {
                let on = crate::config::app_dir().join(self.file).exists();
                self.on.store(if on { 2 } else { 1 }, std::sync::atomic::Ordering::Relaxed);
                on
            }
            n => n == 2,
        }
    }

    fn set(&self, on: bool) {
        if self.get() != on {
            let path = crate::config::app_dir().join(self.file);
            let _ = if on { std::fs::write(path, b"") } else { std::fs::remove_file(path) };
        }
        self.on.store(if on { 2 } else { 1 }, std::sync::atomic::Ordering::Relaxed);
    }
}

/// The person signed out on purpose: Panoram doesn't sign in again by itself until they ask.
static SIGNED_OUT: Marker = Marker::new("signed-out");
/// Setup finished without the account (no connection, or the service made too many from this
/// connection): it's made by the next request that needs it ([`access_token`]).
static WAITING: Marker = Marker::new("account-waiting");

/// The person signed out on purpose. Cheap after the first call.
pub fn signed_out_by_choice() -> bool {
    SIGNED_OUT.get()
}

fn set_signed_out_by_choice(on: bool) {
    SIGNED_OUT.set(on);
}

/// The account is waiting to be made. Cheap after the first call.
pub fn waiting() -> bool {
    !is_signed_in() && WAITING.get()
}

/// Whether this computer has its key (computer_key.rs); in tests with the service faked, always.
fn key_exists() -> bool {
    #[cfg(test)]
    if fake::on() {
        return true;
    }
    crate::computer_key::exists()
}

// --- Deleting the account by voice -----------------------------------------------------------------
//
// An account this computer made has no email or password, so it can't sign in to
// accounts.projord.com to delete it there. Its key deletes it instead (`POST /api/computer/delete`,
// signed like a sign-in): the service switches it off at once, ends every session, and deletes it
// after 30 days unless it's kept (`POST /api/computer/keep`). Asked by voice after a spoken yes
// (care.rs). The agreement to the terms stays on this computer (agreement.rs): the law needs it.

/// The account is set to be deleted: this computer is signed out and makes no new account until
/// the person keeps it. Holds the day it will be deleted, as the service gave it.
static DELETING: Marker = Marker::new("account-deleting");

/// This computer's account is set to be deleted. Cheap after the first call.
pub fn deletion_pending() -> bool {
    DELETING.get()
}

/// The day the account will be deleted, as "January 24, 2027", when the service said.
pub fn deletion_day() -> Option<String> {
    if !deletion_pending() {
        return None;
    }
    let text = std::fs::read_to_string(crate::config::app_dir().join(DELETING.file)).ok()?;
    spoken_day(text.trim())
}

/// "2027-01-24T05:00:00.000Z" (or "2027-01-24") as "January 24, 2027".
fn spoken_day(iso: &str) -> Option<String> {
    let day = chrono::NaiveDate::parse_from_str(iso.get(..10)?, "%Y-%m-%d").ok()?;
    Some(day.format("%B %-d, %Y").to_string())
}

fn set_deleting(delete_on: Option<&str>) {
    if delete_on.is_some() {
        let _ = std::fs::create_dir_all(crate::config::app_dir());
    }
    DELETING.set(delete_on.is_some());
    if let Some(day) = delete_on {
        let _ = std::fs::write(crate::config::app_dir().join(DELETING.file), day);
    }
}

/// How this computer is signed in, for deleting the account.
#[derive(Debug, PartialEq, Eq)]
pub enum Deletes {
    /// An account this computer made, with no email: deleted by voice, with this computer's key.
    ByVoice,
    /// An account with an email (signed in by email or browser, or linked to this computer): it
    /// signs in to accounts.projord.com, where it's deleted.
    OnTheWeb,
    /// Nobody is signed in.
    NoAccount,
}

pub fn deletes() -> Deletes {
    match signed_in() {
        None => Deletes::NoAccount,
        Some(u) if u.email.is_empty() && key_exists() => Deletes::ByVoice,
        Some(_) => Deletes::OnTheWeb,
    }
}

/// Where an account with an email is deleted.
pub const DELETE_PAGE: &str = "https://accounts.projord.com/account/delete";
pub const EMAILS_PAGE: &str = "https://accounts.projord.com/account/emails";
pub const PASSKEYS_PAGE: &str = "https://accounts.projord.com/account/passkeys";

/// Starts deleting this computer's account, after the person's spoken yes: `POST
/// /api/computer/delete`, signed with this computer's key. On success this computer is signed out
/// (the service has ended every session) and remembers the deletion is pending; returns the day it
/// will be deleted ("January 24, 2027"), or None when the service didn't say.
pub fn delete_computer_account() -> Result<Option<String>> {
    let mut access = lock();
    let (_, body) = post_signed("/api/computer/delete", serde_json::json!({}))?;
    if body["ok"].as_bool() != Some(true) {
        return Err(anyhow!("Projord's sign-in service sent an answer Panoram doesn't understand."));
    }
    let day = body["delete_on"].as_str().unwrap_or_default().to_string();
    forget();
    *access = None;
    set_deleting(Some(&day));
    crate::logs::append("account", "set to be deleted, by voice; signed out on this computer");
    Ok(spoken_day(&day))
}

/// Keeps an account set to be deleted: `POST /api/computer/keep`, signed with this computer's key.
/// The account is active again and this computer is signed in to it, as before. When the service
/// no longer has it (its deletion has started), the pending deletion is forgotten here, so a new
/// account can be made.
pub fn keep_computer_account() -> Result<User> {
    let mut access = lock();
    match post_signed("/api/computer/keep", serde_json::json!({})) {
        Ok((_, body)) => {
            let user = keep(&body, &mut access)?;
            set_deleting(None);
            set_signed_out_by_choice(false);
            WAITING.set(false);
            crate::logs::append("account", "kept, by voice; signed in again");
            Ok(user)
        }
        Err(e) => {
            if e.downcast_ref::<ApiError>().is_some_and(|a| a.status == 404) {
                set_deleting(None);
            }
            Err(e)
        }
    }
}

/// Holds an access token for tests on this thread, as if just signed in, without the credential
/// store (on this thread only, so tests that sign in and out elsewhere don't take it away).
#[cfg(test)]
pub fn set_test_access_token(token: &str) {
    TEST_TOKEN.with(|t| *t.borrow_mut() = Some(token.to_string()));
}

#[cfg(test)]
thread_local! {
    static TEST_TOKEN: std::cell::RefCell<Option<String>> = const { std::cell::RefCell::new(None) };
}

/// Drops the access token in memory, so the next [`access_token`] refreshes it: for a service
/// that refused it (expired early, or the session changed).
pub fn drop_access_token() {
    *lock() = None;
}

/// Asks the service whether the session is still open (a token alone stays valid for up to
/// 15 minutes after signing out). For anything that must stop at sign-out.
pub fn me() -> Result<Option<User>> {
    match api(Method::Get, "/api/me", None).json() {
        Ok(None) => Ok(None),
        Ok(Some(body)) => {
            crate::voiceprint::note_place(&body);
            match body.get("agreement_needed").filter(|a| a.is_object()) {
                Some(a) => note_agreement(a),
                None => set_agreement(None),
            }
            Ok(serde_json::from_value(body).ok())
        }
        Err(e) if e.downcast_ref::<ApiError>().is_some_and(|a| a.status == 403 && a.code == "agreement_needed") => Ok(signed_in()),
        Err(e) if e.downcast_ref::<ApiError>().is_some_and(|a| a.status == 401 || a.status == 403) => {
            forget();
            *lock() = None;
            Ok(None)
        }
        Err(e) => Err(e),
    }
}

/// One of the account service's GET pages for the signed-in person. Ok(None) when nobody is
/// signed in (or the session ended).
fn get_signed_in(path: &str) -> Result<Option<serde_json::Value>> {
    match api(Method::Get, path, None).json() {
        Ok(body) => Ok(body),
        Err(e) if e.downcast_ref::<ApiError>().is_some_and(|a| a.status == 401 || a.status == 403) => Ok(None),
        Err(e) => Err(e),
    }
}

/// The name on the signed-in person's Projord profile, if they set one. Read fresh each time,
/// so a change made on accounts.projord.com or in another Projord app shows here.
pub fn profile_name() -> Result<Option<String>> {
    Ok(get_signed_in("/api/profile")?
        .and_then(|p| p["name"].as_str().map(str::trim).filter(|n| !n.is_empty()).map(str::to_string)))
}

/// Changes the name on the signed-in person's Projord profile (the whole name, such as "Sam Lee";
/// profile.rs works out which part changed). Every Projord app that shows the name is told. Ok(None)
/// when nobody is signed in; an error carries the service's own message (a name it won't take, or
/// too many changes in an hour).
pub fn set_profile_name(name: &str) -> Result<Option<String>> {
    match api(Method::Post, "/api/profile", Some(&serde_json::json!({ "name": name }))).json() {
        Ok(body) => Ok(body.and_then(|b| b["name"].as_str().map(str::to_string))),
        Err(e) if e.downcast_ref::<ApiError>().is_some_and(|a| a.status == 401) => Ok(None),
        Err(e) => Err(e),
    }
}

/// What Pano may tell the signed-in person about their own Projord account, when they ask
/// (agent.rs, the projord_account tool). Never a password, token or code: the service doesn't
/// give those out. The name isn't included: Pano writes {name} for it (name.rs), so it stays on
/// this computer. None when nobody is signed in.
pub fn summary() -> Result<Option<String>> {
    let Some(profile) = get_signed_in("/api/profile")? else { return Ok(None) };
    let emails = get_signed_in("/api/emails")?.unwrap_or_default();
    let apps = get_signed_in("/api/apps")?.unwrap_or_default();
    let mut lines = vec!["The user's Projord account (one account for every Projord product):".to_string()];
    lines.push(format!(
        "- Name on the profile: {}",
        if profile["name"].as_str().is_some_and(|n| !n.trim().is_empty()) { "{name} (write {name}; Panoram fills it in)" } else { "not set" }
    ));
    lines.push(format!("- Username: {}", profile["username"].as_str().filter(|u| !u.is_empty()).unwrap_or("not set")));
    lines.push(format!("- Profile picture: {}", if profile["picture_url"].as_str().is_some_and(|u| !u.is_empty()) { "set" } else { "not set" }));
    if let Some(main) = emails["email"].as_str() {
        lines.push(format!("- Main email: {main}"));
    }
    for e in emails["emails"].as_array().into_iter().flatten() {
        let Some(addr) = e["email"].as_str() else { continue };
        let mut line = format!("- Extra email: {addr}");
        if e["company_domain"].as_bool() == Some(true) {
            line.push_str(" (company address");
            if let Some(until) = e["lapses_at"].as_str() {
                line.push_str(&format!(", to verify again by {}", &until[..until.len().min(10)]));
            }
            line.push(')');
        }
        lines.push(line);
    }
    let apps: Vec<String> = apps["apps"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|a| {
            let name = a["name"].as_str()?;
            let first = a["first_used_at"].as_str().map(|d| &d[..d.len().min(10)]).unwrap_or("?");
            let last = a["last_used_at"].as_str().map(|d| &d[..d.len().min(10)]).unwrap_or("?");
            let on = if a["signed_in"].as_bool() == Some(true) { ", signed in now" } else { "" };
            Some(format!("  - {name}: first used {first}, last used {last}{on}"))
        })
        .collect();
    if !apps.is_empty() {
        lines.push("- Projord apps used with this account:".to_string());
        lines.extend(apps);
    }
    lines.push("Changes are made at accounts.projord.com (name, username, picture, emails, password).".to_string());
    Ok(Some(lines.join("\n")))
}

/// Signs out on this computer. The sign-in is forgotten here even if the service can't be
/// reached; the service then ends the session when it's 60 days unused.
pub fn sign_out() {
    let mut access = lock();
    if let Some(stored) = load() {
        let _ = post("/api/sign-out", serde_json::json!({ "refresh_token": stored.refresh_token }));
    }
    forget();
    *access = None;
    set_signed_out_by_choice(true);
}

/// Signs in with PANORAM_ACCOUNT_EMAIL and PANORAM_ACCOUNT_PASSWORD, refreshes, asks who's
/// signed in, signs out, and checks the session is gone: `Panoram --account-check`. Uses the
/// real credential store and service; sends no email for an account whose sign-up is finished.
pub fn check() -> Result<Vec<String>> {
    let email = std::env::var("PANORAM_ACCOUNT_EMAIL")?;
    let password = std::env::var("PANORAM_ACCOUNT_PASSWORD")?;
    let mut out = vec![];
    let user = match sign_in(&email, &password)? {
        SignIn::Done(u) => u,
        SignIn::NeedsCode => return Err(anyhow!("that account's sign-up isn't finished")),
    };
    out.push(format!("signed in: {}", user.id));
    out.push(format!("stored: {}", signed_in().as_ref() == Some(&user)));
    let first = access_token()?.ok_or_else(|| anyhow!("no access token after signing in"))?;
    // Force a refresh: the refresh token rotates and a new access token comes back.
    if let Some(a) = lock().as_mut() {
        a.expires_at = 0;
    }
    let second = access_token()?.ok_or_else(|| anyhow!("refresh signed out"))?;
    out.push(format!("refreshed: {}", first != second));
    out.push(format!("me: {}", me()?.is_some_and(|u| u == user)));
    let wrong = sign_in(&email, "not the password");
    out.push(format!(
        "wrong password refused: {}",
        wrong.err().and_then(|e| e.downcast::<ApiError>().ok()).map(|a| format!("{} ({})", a.message, a.code)).unwrap_or_else(|| "NO".into())
    ));
    sign_out();
    out.push(format!("signed out, stored: {}", signed_in().is_some()));
    out.push(format!("access token after sign-out: {}", access_token()?.is_some()));
    Ok(out)
}

/// The account service, faked for tests on the thread that sets it: each call's path is kept, a
/// challenge is answered by itself, and the rest by the test's function.
#[cfg(test)]
pub(crate) mod fake {
    use super::ApiError;
    use serde_json::Value;
    use std::cell::RefCell;

    type Service = Box<dyn Fn(&str, &Value) -> anyhow::Result<(u16, Value)>>;
    thread_local! {
        static SERVICE: RefCell<Option<Service>> = RefCell::new(None);
        static CALLS: RefCell<Vec<String>> = const { RefCell::new(Vec::new()) };
    }

    pub fn set(f: impl Fn(&str, &Value) -> anyhow::Result<(u16, Value)> + 'static) {
        SERVICE.with(|s| *s.borrow_mut() = Some(Box::new(f)));
        CALLS.with(|c| c.borrow_mut().clear());
    }

    pub fn clear() {
        SERVICE.with(|s| *s.borrow_mut() = None);
    }

    pub fn on() -> bool {
        SERVICE.with(|s| s.borrow().is_some())
    }

    /// The paths called since [`set`], challenges left out.
    pub fn calls() -> Vec<String> {
        CALLS.with(|c| c.borrow().clone())
    }

    pub(super) fn answer(path: &str, body: &Value) -> Option<anyhow::Result<(u16, Value)>> {
        if !on() {
            return None;
        }
        if path == "/api/computer/challenge" {
            return Some(Ok((200, serde_json::json!({ "challenge": "c-1" }))));
        }
        CALLS.with(|c| c.borrow_mut().push(path.to_string()));
        SERVICE.with(|s| s.borrow().as_ref().map(|f| f(path, body)))
    }

    /// An error as the service sends it.
    pub fn error(status: u16, code: &str, message: &str, delete_on: Option<&str>) -> anyhow::Error {
        ApiError { status, code: code.into(), message: message.into(), delete_on: delete_on.map(str::to_string), retry_after: None }.into()
    }

    /// A session as sign-in, refresh and keep send it, for an account with no email.
    pub fn session(id: &str) -> Value {
        serde_json::json!({ "user": { "id": id, "email": null }, "access_token": "at-1", "refresh_token": "rt-1", "expires_in": 900 })
    }
}

/// Signs in as the service's `session` says, for tests elsewhere.
#[cfg(test)]
pub(crate) fn test_sign_in(session: &serde_json::Value) {
    keep(session, &mut lock()).expect("a session");
}

/// Signs out here, for tests elsewhere, with nothing sent.
#[cfg(test)]
pub(crate) fn test_sign_out() {
    forget();
    *lock() = None;
    set_deleting(None);
}

/// Tests that sign in, delete or keep take turns: the credential store and markers are shared.
#[cfg(test)]
pub(crate) static TEST_TURN: Mutex<()> = Mutex::new(());

#[cfg(test)]
mod tests {

    #[test]
    fn each_agreement_goes_with_its_version() {
        let mut body = serde_json::json!({});
        with_agreements(&mut body, Some(("a".into(), 5)), Some(("b".into(), 7)));
        assert_eq!(body, serde_json::json!({"agreement_id": "a", "terms_version": 5, "training_agreement_id": "b", "training_terms_version": 7}));
        let mut none = serde_json::json!({"platform": "windows"});
        with_agreements(&mut none, None, None);
        assert_eq!(none, serde_json::json!({"platform": "windows"}));
    }
    use super::*;

    #[test]
    fn reads_service_errors() {
        let res = ureq::http::Response::builder()
            .status(400)
            .body(ureq::Body::builder().data(r#"{"error":{"code":"invalid_credentials","message":"That email and password don't match."}}"#))
            .unwrap();
        let err = read(res).unwrap_err();
        let api = err.downcast_ref::<ApiError>().unwrap();
        assert_eq!((api.status, api.code.as_str()), (400, "invalid_credentials"));
        assert_eq!(err.to_string(), "That email and password don't match.");
    }

    #[test]
    fn reads_an_agreement_to_ask_for() {
        let res = ureq::http::Response::builder()
            .status(403)
            .body(ureq::Body::builder().data(
                r#"{"error":{"code":"agreement_needed","message":"We've updated our Terms and Privacy Policy","documents":[
                    {"id":"terms","name":"Terms of Service","url":"https://projord.com/terms","version":"2"},
                    {"id":"privacy","name":"Privacy Policy","url":"https://projord.com/privacy","version":3},
                    {"id":"other","name":"Elsewhere","url":"https://example.com/x","version":"1"}],
                    "agree_url":"https://accounts.projord.com/sign-in?product=panoram"}}"#,
            ))
            .unwrap();
        let err = read(res).unwrap_err();
        assert!(is_agreement_needed(&err));
        assert!(!crate::projord::fails_over(&err), "every model would say the same");
        assert!(is_agreement_needed(&anyhow::Error::new(NeedsAgreement).context("asking")));
        let a = agreement_needed().expect("kept to ask by voice");
        // Only Projord's own pages are shown as links.
        assert_eq!(a.documents.iter().map(|d| (d.id.as_str(), d.version.as_str())).collect::<Vec<_>>(), [("terms", "2"), ("privacy", "3")]);
        assert_eq!(versions(&a), serde_json::json!({ "terms": "2", "privacy": "3" }));
        assert!(parse_agreement(&serde_json::json!({ "documents": [] })).is_none());
        set_agreement(None);
    }

    #[test]
    fn reads_short_errors_and_accounts_without_email() {
        let res = ureq::http::Response::builder().status(429).body(ureq::Body::builder().data(r#"{"error":"too_many_new_accounts"}"#)).unwrap();
        let err = read(res).unwrap_err();
        assert_eq!(err.downcast_ref::<ApiError>().map(|a| (a.status, a.code.as_str())), Some((429, "too_many_new_accounts")));
        let u: User = serde_json::from_value(serde_json::json!({ "id": "a1", "email": null })).unwrap();
        assert_eq!(u, User { id: "a1".into(), email: String::new() });
        let u: User = serde_json::from_value(serde_json::json!({ "id": "a1" })).unwrap();
        assert_eq!(u.email, "");
    }

    #[test]
    fn starts_a_link_only_on_projord() {
        let ok = serde_json::json!({ "link_id": "l1", "user_code": "WDJB-MJHT", "verify_url": "https://accounts.projord.com/device", "expires_in": 600 });
        let d = parse_link_start(&ok).unwrap();
        assert!(d.link);
        assert_eq!(d.user_code, "WDJB-MJHT");
        let mut bad = ok.clone();
        bad["verify_url"] = "https://accounts.projord.com.evil.example/device".into();
        assert!(parse_link_start(&bad).is_none());
    }

    #[test]
    fn starts_a_browser_sign_in_only_on_projord() {
        let ok = serde_json::json!({
            "device_code": "d3v1c3-c0de-that-stays-here-0123456789",
            "user_code": "WDJB-MJHT",
            "verify_url": "https://accounts.projord.com/device?code=WDJB-MJHT",
            "interval": 5,
            "expires_in": 600
        });
        let d = parse_device_start(&ok).unwrap();
        assert_eq!((d.user_code.as_str(), d.interval, d.expires_in), ("WDJB-MJHT", Duration::from_secs(5), Duration::from_secs(600)));
        for url in ["https://accounts.projord.com.evil.example/device", "http://accounts.projord.com/device", "panoram://signed-in"] {
            let mut bad = ok.clone();
            bad["verify_url"] = url.into();
            assert!(parse_device_start(&bad).is_none(), "{url}");
        }
        let mut short = ok.clone();
        short["device_code"] = "short".into();
        assert!(parse_device_start(&short).is_none());
    }

    /// Deleting by voice signs this computer out and remembers the deletion; while it's pending no
    /// request makes a new account; keeping it signs in again and forgets it.
    #[test]
    fn delete_then_keep_with_the_computers_key() {
        let _turn = TEST_TURN.lock().unwrap_or_else(|e| e.into_inner());
        fake::set(|path, body| {
            assert_eq!(body["signature"], "signed:c-1", "{path} is signed");
            match path {
                "/api/computer/delete" => Ok((200, serde_json::json!({ "ok": true, "delete_on": "2027-01-24T05:00:00.000Z" }))),
                "/api/computer/keep" => Ok((200, fake::session("a1"))),
                other => panic!("unexpected call {other}"),
            }
        });
        keep(&fake::session("a1"), &mut lock()).unwrap();
        assert_eq!(deletes(), Deletes::ByVoice);
        assert_eq!(delete_computer_account().unwrap().as_deref(), Some("January 24, 2027"));
        assert!(signed_in().is_none() && !is_signed_in(), "signed out here");
        assert!(lock().is_none(), "no token in memory");
        assert!(deletion_pending());
        assert_eq!(deletion_day().as_deref(), Some("January 24, 2027"));
        assert!(!signed_out_by_choice(), "kept apart from signing out");
        assert!(crate::tester::account_held(), "the Training Program pauses");
        // Nothing makes a new account while it's pending.
        assert!(matches!(computer_account(), Ready::Deleting));
        assert_eq!(access_token().unwrap(), None);
        assert_eq!(fake::calls(), ["/api/computer/delete"]);

        let user = keep_computer_account().unwrap();
        assert_eq!(user.id, "a1");
        assert!(is_signed_in() && !deletion_pending() && deletion_day().is_none());
        assert!(!crate::tester::account_held(), "the Training Program goes on as before");
        assert_eq!(fake::calls(), ["/api/computer/delete", "/api/computer/keep"]);
        forget();
        *lock() = None;
        fake::clear();
    }

    /// Downloaded while signed in: the account held for this computer is the one it gets.
    #[test]
    fn a_download_starts_on_the_persons_account() {
        let _turn = TEST_TURN.lock().unwrap_or_else(|e| e.into_inner());
        forget();
        fake::set(|path, _| match path {
            "/api/computer/account" => {
                let mut s = fake::session("mine");
                s["joined"] = true.into();
                s["user"]["email"] = "sam@example.com".into();
                Ok((201, s))
            }
            other => panic!("unexpected call {other}"),
        });
        let (_, body) = post("/api/computer/account", serde_json::json!({})).unwrap();
        let user = keep(&body, &mut lock()).unwrap();
        assert_eq!(crate::one_account::yours_line(&user.email), "You're signed in to Projord as sam@example.com. If that isn't you, I can use a different account.");
        forget();
        *lock() = None;
        fake::clear();
    }

    /// An account with an email is deleted on accounts.projord.com, not by voice.
    #[test]
    fn accounts_with_an_email_delete_on_the_web() {
        let _turn = TEST_TURN.lock().unwrap_or_else(|e| e.into_inner());
        fake::set(|p, _| panic!("unexpected call {p}"));
        forget();
        assert_eq!(deletes(), Deletes::NoAccount);
        keep(&serde_json::json!({ "user": { "id": "a2", "email": "sam@example.com" }, "access_token": "t", "refresh_token": "r", "expires_in": 900 }), &mut lock()).unwrap();
        assert_eq!(deletes(), Deletes::OnTheWeb);
        forget();
        *lock() = None;
        fake::clear();
    }

    /// Sign-in answering that the account is set to be deleted (from another computer, or before a
    /// restart): remembered, and no new account is made in its place.
    #[test]
    fn deletion_scheduled_makes_no_new_account() {
        let _turn = TEST_TURN.lock().unwrap_or_else(|e| e.into_inner());
        forget();
        set_deleting(None);
        fake::set(|path, _| match path {
            "/api/computer/signin" => Err(fake::error(403, "deletion_scheduled", "Your account is set to be deleted on January 24, 2027.", Some("2027-01-24T05:00:00.000Z"))),
            other => panic!("unexpected call {other}: no new account while it's pending"),
        });
        assert!(matches!(computer_account_now(), Ready::Deleting));
        assert!(deletion_pending() && crate::tester::account_held());
        assert_eq!(deletion_day().as_deref(), Some("January 24, 2027"));
        assert_eq!(fake::calls(), ["/api/computer/signin"]);
        // Kept from elsewhere and gone here: a 404 forgets the pending deletion.
        fake::set(|_, _| Err(fake::error(404, "unknown_key", "This computer isn\u{2019}t on a Projord account.", None)));
        assert!(keep_computer_account().is_err());
        assert!(!deletion_pending());
        fake::clear();
    }

}

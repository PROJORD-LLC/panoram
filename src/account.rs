//! Signing in with a Projord account: one email and password for every Projord product, through
//! Projord's sign-in service at accounts.projord.com (design: projord-accounts repo,
//! docs/DESIGN.md). Panoram uses its own form and calls the service's API; nobody is sent to a
//! web page to sign in.
//!
//! The refresh token is kept in the system's credential store (Windows Credential Manager, the
//! macOS Keychain, the Secret Service on Linux), never in config.json. The access token lasts 15
//! minutes and is kept in memory only.
//!
//! Used for "Sign in" on the first screen, to make a signed-in copy's note results count more
//! (notes.rs), and later the AI that comes with a paid Projord account.

use anyhow::{anyhow, Result};
use serde::{Deserialize, Serialize};
use std::sync::Mutex;
use std::time::Duration;

pub const ACCOUNTS_URL: &str = "https://accounts.projord.com";
/// What the service calls Panoram: its emails then say "Panoram" and sessions record it.
const PRODUCT: &str = "panoram";
/// The credential store entry.
const SERVICE: &str = "Panoram";
const ENTRY: &str = "projord-account";
/// An access token this close to expiring is refreshed first.
const REFRESH_BEFORE_S: i64 = 60;

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct User {
    pub id: String,
    pub email: String,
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

/// An answer from the service that people should see, such as "That email and password don't match."
#[derive(Debug)]
pub struct ApiError {
    pub status: u16,
    pub code: String,
    pub message: String,
}

impl std::fmt::Display for ApiError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for ApiError {}

pub enum SignIn {
    Done(User),
    /// Sign-up was never finished: a code was emailed; pass it to `verify`.
    NeedsCode { account_id: String },
}

fn agent() -> &'static ureq::Agent {
    static AGENT: std::sync::OnceLock<ureq::Agent> = std::sync::OnceLock::new();
    AGENT.get_or_init(|| {
        ureq::Agent::config_builder()
            .http_status_as_error(false)
            .timeout_global(Some(Duration::from_secs(20)))
            .build()
            .into()
    })
}

fn now_s() -> i64 {
    chrono::Utc::now().timestamp()
}

/// The JSON answer, or the service's error with its message.
fn read(mut res: ureq::http::Response<ureq::Body>) -> Result<(u16, serde_json::Value)> {
    let status = res.status().as_u16();
    let body: serde_json::Value = res.body_mut().read_json().unwrap_or_default();
    if (200..300).contains(&status) {
        return Ok((status, body));
    }
    let err = &body["error"];
    Err(ApiError {
        status,
        code: err["code"].as_str().unwrap_or("server_error").to_string(),
        message: err["message"]
            .as_str()
            .unwrap_or("Couldn't reach Projord's sign-in service. Try again in a moment.")
            .to_string(),
    }
    .into())
}

fn post(path: &str, mut body: serde_json::Value) -> Result<(u16, serde_json::Value)> {
    body["product"] = PRODUCT.into();
    let res = agent()
        .post(format!("{ACCOUNTS_URL}{path}"))
        .send_json(&body)
        .map_err(|e| anyhow!("Couldn't reach Projord's sign-in service ({e}). Check your connection and try again."))?;
    read(res)
}

fn entry() -> Result<keyring::Entry> {
    Ok(keyring::Entry::new(SERVICE, ENTRY)?)
}

fn load() -> Option<Stored> {
    let text = entry().ok()?.get_password().ok()?;
    serde_json::from_str(&text).ok()
}

fn store(s: &Stored) -> Result<()> {
    entry()?
        .set_password(&serde_json::to_string(s)?)
        .map_err(|e| anyhow!("Couldn't save the sign-in in this computer's credential store: {e}"))
}

fn forget() {
    if let Ok(e) = entry() {
        let _ = e.delete_credential();
    }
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
    let expires_at = session["expires_at"].as_i64().unwrap_or_else(|| now_s() + session["expires_in"].as_i64().unwrap_or(0));
    store(&Stored { refresh_token, user: user.clone() })?;
    *access = Some(Access { token, expires_at });
    Ok(user)
}

fn lock() -> std::sync::MutexGuard<'static, Option<Access>> {
    SESSION.lock().unwrap_or_else(|e| e.into_inner())
}

// Creating an account and resetting a password need Turnstile's bot check, which only runs in a
// web page, so for these two the sign-in form opens accounts.projord.com in the browser. The page
// names Panoram, its emails say Panoram, and when it's done it says to come back here and sign in.

/// The page for creating a Projord account.
pub fn sign_up_url() -> String {
    format!("{ACCOUNTS_URL}/sign-up?product={PRODUCT}")
}

/// The page for resetting a forgotten password.
pub fn forgot_url() -> String {
    format!("{ACCOUNTS_URL}/forgot?product={PRODUCT}")
}

/// Who is signed in on this computer, without asking the service. None when nobody is.
pub fn signed_in() -> Option<User> {
    load().map(|s| s.user)
}

pub fn sign_in(email: &str, password: &str) -> Result<SignIn> {
    let mut access = lock();
    let (status, body) = post("/api/sign-in", serde_json::json!({ "email": email.trim(), "password": password }))?;
    if status == 202 || body["needs_code"].as_bool() == Some(true) {
        let account_id = body["account_id"].as_str().unwrap_or_default().to_string();
        return Ok(SignIn::NeedsCode { account_id });
    }
    Ok(SignIn::Done(keep(&body, &mut access)?))
}

/// Finishes a sign-up with the 6-digit code that was emailed.
pub fn verify(account_id: &str, code: &str) -> Result<User> {
    let mut access = lock();
    let code: String = code.chars().filter(|c| c.is_ascii_digit()).collect();
    let (_, body) = post("/api/sign-up/verify", serde_json::json!({ "account_id": account_id, "code": code }))?;
    keep(&body, &mut access)
}

/// A current access token for Projord's services, refreshing it when it's about to run out.
/// Ok(None) when nobody is signed in, or the session ended (signed out elsewhere, password
/// changed, or 60 days unused); the sign-in on this computer is then forgotten.
pub fn access_token() -> Result<Option<String>> {
    let mut access = lock();
    if let Some(a) = access.as_ref() {
        if a.expires_at - now_s() > REFRESH_BEFORE_S {
            return Ok(Some(a.token.clone()));
        }
    }
    let Some(stored) = load() else {
        *access = None;
        return Ok(None);
    };
    match post("/api/refresh", serde_json::json!({ "refresh_token": stored.refresh_token })) {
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

/// Asks the service whether the session is still open (a token alone stays valid for up to
/// 15 minutes after signing out). For anything that must stop at sign-out.
pub fn me() -> Result<Option<User>> {
    let Some(token) = access_token()? else { return Ok(None) };
    let res = agent()
        .get(format!("{ACCOUNTS_URL}/api/me"))
        .header("authorization", format!("Bearer {token}"))
        .call()
        .map_err(|e| anyhow!("Couldn't reach Projord's sign-in service ({e})."))?;
    match read(res) {
        Ok((_, body)) => Ok(serde_json::from_value(body).ok()),
        Err(e) if e.downcast_ref::<ApiError>().is_some_and(|a| a.status == 401 || a.status == 403) => {
            forget();
            *lock() = None;
            Ok(None)
        }
        Err(e) => Err(e),
    }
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
        SignIn::NeedsCode { .. } => return Err(anyhow!("that account's sign-up isn't finished")),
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

#[cfg(test)]
mod tests {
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
}

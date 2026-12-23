//! Connections kept in the Projord account (projord-accounts repo, worker/connections.js), so a
//! service or AI key connected on one computer works on every computer signed in to the same
//! account, and the account's Connections page lists it and can disconnect it.
//!
//! - **Sealed end to end** (e2e.rs): a service's sign-in and an AI key go to the account sealed
//!   with the account's key, which only the person's devices hold (records `connection.<id>` and
//!   `ai_key.<id>`). Projord keeps the sealed text and can't open it.
//! - **Signed in to Projord, with the key here:** a new sign-in is moved into the account right
//!   after connecting, and the copy in this computer's credential store is deleted. When the
//!   account has no key yet, it's made here ([`crate::e2e::ensure_key`]).
//! - **Renewing:** Panoram reads the sealed sign-in, opens it, and keeps the access token in
//!   memory only. When it runs out, Panoram asks the account for the renewal lock, renews at the
//!   service and sends the new sign-in back sealed; another computer asking meanwhile waits and
//!   reads that one. So two computers never renew at once (many services cancel the old renewal
//!   key at each renewal).
//! - **Without the key here** (a new computer): connections from the account are listed but wait,
//!   and Panoram asks the account's other devices for the key ([`crate::e2e::ask_for_key`]).
//!   What's connected here stays here until the key arrives.
//! - **Not signed in:** everything stays on this computer, as before. Signing in later moves what
//!   was connected here into the account.
//! - **Keeping in step** ([`sync`]): at start, when someone signs in, and every 5 minutes, the
//!   account's list is read. A connection made on another computer is added here; one
//!   disconnected on the website is dropped here (a Projord add-on is turned off, an AI key is
//!   removed); one disconnected here is removed from the account. `connections-in-account.json`
//!   remembers which ones the account held at the last read (and each AI key's version and a
//!   fingerprint), which is how "new elsewhere" and "removed elsewhere" are told apart.

use super::{oauth, Saved};
use crate::config::Provider;
use crate::e2e::AccountKey;
use anyhow::{anyhow, Result};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;
use std::time::{Duration, Instant};

/// How often the account's list is read while Panoram runs.
const SYNC_EVERY: Duration = Duration::from_secs(300);
/// An access token whose service didn't say when it runs out is read again after this long.
const NO_EXPIRY_KEPT: Duration = Duration::from_secs(300);
/// How many times a renewal waits for another computer's before giving up.
const WAIT_TRIES: usize = 8;

/// What a tool is told when a connection waits for the account's key on this computer.
const NO_KEY_HERE: &str = "this connection is kept in the user's Projord account, sealed with a key this computer doesn't have yet. Panoram has asked the user's other devices for it and shown the code to allow on wallet.projord.com";

// ───────────────────────────── Talking to the account ─────────────────────────────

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

/// The account's refusal, with its code (`not_connected`, `renewing`, `key_changed`...).
#[derive(Debug)]
pub struct Refused {
    pub code: String,
    pub message: String,
    /// Seconds to wait (`renewing`).
    pub retry_after: Option<u64>,
}

impl std::fmt::Display for Refused {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for Refused {}

/// One call to the account's connections API. Ok(None) when nobody is signed in.
fn call(path: &str, body: Option<Value>) -> Result<Option<Value>> {
    let url = format!("{}{path}", crate::account::ACCOUNTS_URL);
    crate::gate::check(&url)?;
    let Some(token) = crate::account::access_token()? else { return Ok(None) };
    let auth = format!("Bearer {token}");
    let res = match body {
        Some(b) => agent().post(&url).header("authorization", &auth).send_json(b),
        None => agent().get(&url).header("authorization", &auth).call(),
    };
    let mut res = res.map_err(|e| anyhow!("couldn't reach your Projord account ({e})"))?;
    let status = res.status().as_u16();
    let v: Value = res.body_mut().read_json().unwrap_or_default();
    if (200..300).contains(&status) {
        return Ok(Some(v));
    }
    if status == 401 {
        crate::account::drop_access_token();
    }
    let e = &v["error"];
    Err(Refused {
        code: e["code"].as_str().unwrap_or("server_error").to_string(),
        message: e["message"].as_str().unwrap_or("Your Projord account didn't answer. Try again in a moment.").to_string(),
        retry_after: e["retry_after"].as_u64(),
    }
    .into())
}

fn refused(e: &anyhow::Error) -> Option<&Refused> {
    e.downcast_ref::<Refused>()
}

fn refused_as(e: &anyhow::Error, code: &str) -> bool {
    refused(e).is_some_and(|r| r.code == code)
}

/// A connection as the account lists it.
#[derive(Deserialize, Debug, Clone, PartialEq)]
pub struct Remote {
    pub id: String,
    pub kind: String,
    pub name: String,
    #[serde(default)]
    pub url: Option<String>,
    #[serde(default)]
    pub checked: bool,
    /// For one of Projord's own: the version of its part of the Connection Terms agreed to
    /// (terms.rs), as text. For an AI key: its last 4 characters.
    #[serde(default)]
    pub hint: Option<String>,
    /// The version of its sealed sign-in or key (None: it has none).
    #[serde(default)]
    pub sealed_version: Option<i64>,
}

fn list() -> Result<Option<Vec<Remote>>> {
    let Some(v) = call("/api/connections", None)? else { return Ok(None) };
    Ok(Some(serde_json::from_value(v["connections"].clone()).unwrap_or_default()))
}

/// The record kind a service's sealed sign-in is kept under.
fn sign_in_kind(id: &str) -> String {
    format!("connection.{id}")
}

/// The record kind an AI key is kept under.
fn ai_key_kind(id: &str) -> String {
    format!("ai_key.{id}")
}

/// The sealed form the account takes: `{ ciphertext, key_id }`.
fn sealed(key: &[u8; 32], account: &str, kind: &str, value: &Value) -> Result<Value> {
    Ok(json!({ "ciphertext": crate::e2e::seal_record(key, account, kind, value)?, "key_id": crate::e2e::key_id(key) }))
}

// ───────────────────────────── What the account held at the last read ─────────────────────────────

/// An AI key as the account held it at the last read.
#[derive(Serialize, Deserialize, Default, Debug, Clone, PartialEq)]
struct AiKept {
    /// Its sealed record's version.
    version: i64,
    /// A fingerprint of the key (not the key): tells whether it changed here since.
    fp: String,
}

#[derive(Serialize, Deserialize, Default, Debug, Clone, PartialEq)]
struct Kept {
    /// The account they're in: another account signing in starts again.
    account: String,
    ids: Vec<String>,
    /// AI keys: service id (`anthropic`) → what the account held.
    #[serde(default)]
    ai: HashMap<String, AiKept>,
}

fn kept_path() -> std::path::PathBuf {
    crate::config::app_dir().join("connections-in-account.json")
}

fn load_kept() -> Kept {
    std::fs::read_to_string(kept_path()).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default()
}

fn save_kept(k: &Kept) {
    if let Ok(t) = serde_json::to_string(k) {
        let _ = std::fs::write(kept_path(), t);
    }
}

/// Whether this connection's sign-in is kept in the Projord account rather than on this computer.
pub fn is_kept(id: &str) -> bool {
    load_kept().ids.iter().any(|i| i == id)
}

fn set_kept(id: &str, on: bool) {
    let mut k = load_kept();
    k.ids.retain(|i| i != id);
    if on {
        if k.account.is_empty() {
            k.account = crate::account::signed_in().map(|u| u.id).unwrap_or_default();
        }
        k.ids.push(id.to_string());
    }
    save_kept(&k);
}

// ───────────────────────────── Access tokens ─────────────────────────────

/// Access tokens in use: id → (token, Unix seconds it runs out (0: not said), when read).
static ACCESS: Mutex<Option<HashMap<String, (String, i64, Instant)>>> = Mutex::new(None);

fn cached(id: &str) -> Option<String> {
    let now = chrono::Utc::now().timestamp();
    let guard = ACCESS.lock().ok()?;
    let (token, expires, at) = guard.as_ref()?.get(id)?;
    let fresh = if *expires > 0 { expires - 60 > now } else { at.elapsed() < NO_EXPIRY_KEPT };
    fresh.then(|| token.clone())
}

fn remember(id: &str, t: &oauth::Tokens) {
    if let Ok(mut a) = ACCESS.lock() {
        a.get_or_insert_with(HashMap::new).insert(id.to_string(), (t.access.clone(), t.expires_at, Instant::now()));
    }
}

fn forget_access(id: &str) {
    if let Ok(mut a) = ACCESS.lock() {
        if let Some(m) = a.as_mut() {
            m.remove(id);
        }
    }
}

/// The account's key on this computer, for a signed-in account. Err: it waits for the key (a
/// handoff was asked for), or nobody is signed in.
fn key_here(account: &str) -> Result<Option<[u8; 32]>> {
    match crate::e2e::account_key(account)? {
        AccountKey::Here(k) => Ok(Some(k)),
        AccountKey::Elsewhere => Err(anyhow!(NO_KEY_HERE)),
        // No key: nothing can have been sealed for this account.
        AccountKey::None => Ok(None),
    }
}

/// A sign-in as the account holds it: opened, with its version.
struct Read {
    tokens: Option<oauth::Tokens>,
    version: i64,
    needs_sign_in: bool,
}

fn read_sign_in(id: &str, account: &str, key: &[u8; 32]) -> Result<Read> {
    let v = match call("/api/connections/sealed", Some(json!({ "id": id }))) {
        Ok(Some(v)) => v,
        Ok(None) => return Err(anyhow!("nobody is signed in to Projord on this computer")),
        Err(e) if refused_as(&e, "not_connected") => {
            // Disconnected on the website or another computer since the last read.
            drop_here(id);
            return Err(anyhow!("it was disconnected in the user's Projord account"));
        }
        Err(e) => return Err(e),
    };
    Ok(open_answer(&v["sealed"], id, account, key, v["needs_sign_in"].as_bool().unwrap_or(false)))
}

/// Opens `{ ciphertext, key_id, version }`. One sealed with another key (made again on another
/// device) opens to nothing: connecting again is needed.
fn open_answer(s: &Value, id: &str, account: &str, key: &[u8; 32], needs_sign_in: bool) -> Read {
    let version = s["version"].as_i64().unwrap_or(0);
    let tokens = s["ciphertext"]
        .as_str()
        .and_then(|c| crate::e2e::open_record(key, account, &sign_in_kind(id), c).ok())
        .and_then(|v| serde_json::from_value(v).ok());
    Read { tokens, version, needs_sign_in }
}

/// A working access token for a connection kept in the account (oauth.rs `access` for these):
/// from memory while it lasts, else read from the account and opened here, renewed here under
/// the account's lock when it ran out (`force`: the service turned the last one down). Ok(None):
/// the sign-in can't be renewed, so connecting again is needed (or the service needs no sign-in).
pub fn access(id: &str, force: bool) -> Result<Option<String>> {
    if !force {
        if let Some(t) = cached(id) {
            return Ok(Some(t));
        }
    }
    forget_access(id);
    let Some(user) = crate::account::signed_in() else {
        return Err(anyhow!("this connection's sign-in is kept in the user's Projord account, and nobody is signed in to Projord on this computer. Tell the user to sign in to Projord to use it"));
    };
    let Some(key) = key_here(&user.id)? else { return Ok(None) };
    let mut read = read_sign_in(id, &user.id, &key)?;
    for _ in 0..WAIT_TRIES {
        let Some(mut tokens) = read.tokens.take() else { return Ok(None) };
        if !force && oauth::usable(&tokens) {
            remember(id, &tokens);
            return Ok(Some(tokens.access));
        }
        if read.needs_sign_in && !force {
            return Ok(None);
        }
        let lock = match call("/api/connections/lock", Some(json!({ "id": id, "version": read.version }))) {
            Ok(Some(v)) => v,
            Ok(None) => return Err(anyhow!("nobody is signed in to Projord on this computer")),
            Err(e) if refused_as(&e, "renewing") => {
                // Another computer is renewing it: wait, then read the one it renewed.
                let wait = refused(&e).and_then(|r| r.retry_after).unwrap_or(2).clamp(1, 5);
                std::thread::sleep(Duration::from_secs(wait));
                read = read_sign_in(id, &user.id, &key)?;
                continue;
            }
            Err(e) if refused_as(&e, "not_connected") => {
                drop_here(id);
                return Err(anyhow!("it was disconnected in the user's Projord account"));
            }
            Err(e) => return Err(e),
        };
        if lock["sealed"].is_object() {
            // Renewed by another computer since it was read: use that one.
            let newer = open_answer(&lock["sealed"], id, &user.id, &key, false);
            let Some(t) = newer.tokens else { return Ok(None) };
            remember(id, &t);
            return Ok(Some(t.access));
        }
        let lease = lock["lease"].as_str().unwrap_or_default().to_string();
        let unlock = |gone: bool| {
            let _ = call("/api/connections/unlock", Some(json!({ "id": id, "lease": lease, "gone": gone })));
        };
        match oauth::refresh(&mut tokens) {
            Ok(true) => {}
            Ok(false) => {
                unlock(true);
                return Ok(None);
            }
            Err(e) => {
                unlock(false);
                return Err(e);
            }
        }
        let s = sealed(&key, &user.id, &sign_in_kind(id), &serde_json::to_value(&tokens)?)?;
        let body = json!({ "id": id, "lease": lease, "version": read.version, "ciphertext": s["ciphertext"], "key_id": s["key_id"] });
        if let Err(e) = call("/api/connections/renewed", Some(body)) {
            // The new token works either way; the account keeps whichever it has.
            crate::logs::append("connectors", &format!("a renewed sign-in wasn't kept in the Projord account: {e:#}"));
            if refused_as(&e, "key_changed") {
                crate::e2e::forget_key_id();
            }
        }
        remember(id, &tokens);
        return Ok(Some(tokens.access));
    }
    Err(anyhow!("another of the user's computers is renewing this sign-in. Try again in a moment"))
}

// ───────────────────────────── Moving in, and removing ─────────────────────────────

/// Moves a connection into the account when someone is signed in and this computer has the
/// account's key (made here when the account has none): its sign-in goes up sealed, and the copy
/// in this computer's credential store is deleted. Ok(false) when it stays here (nobody signed
/// in, or the key is on another device and was asked for).
pub fn move_in(s: &Saved) -> Result<bool> {
    let Some(user) = crate::account::signed_in() else { return Ok(false) };
    let tokens = oauth::load(&s.id);
    let mut body = json!({ "kind": "service", "id": s.id, "name": s.name, "url": s.url, "checked": s.checked });
    if let Some(t) = &tokens {
        let Some(key) = crate::e2e::ensure_key(&user.id)? else { return Ok(false) };
        body["sealed"] = sealed(&key, &user.id, &sign_in_kind(&s.id), &serde_json::to_value(t)?)?;
    }
    match call("/api/connections/save", Some(body)) {
        Ok(Some(_)) => {}
        Ok(None) => return Ok(false),
        Err(e) if refused_as(&e, "key_changed") || refused_as(&e, "no_key") => {
            crate::e2e::forget_key_id();
            return Ok(false);
        }
        Err(e) => return Err(e),
    }
    set_kept(&s.id, true);
    forget_access(&s.id);
    oauth::delete_here(&s.id);
    crate::logs::append("connectors", &format!("{} moved into the Projord account", s.name));
    Ok(true)
}

/// A new sign-in was just made on this computer (connecting again after one ran out): it's used
/// from here until [`after_connect`] moves it into the account, replacing the one there.
pub fn signed_in_here(id: &str) {
    forget_access(id);
    if is_kept(id) {
        set_kept(id, false);
    }
}

/// Right after connecting: moved into the account in the background, when someone is signed in.
pub fn after_connect(s: Saved) {
    if !crate::account::is_signed_in() {
        return;
    }
    let _ = std::thread::Builder::new().name("connection-move".into()).spawn(move || {
        if let Err(e) = move_in(&s) {
            crate::logs::append("connectors", &format!("{} stays on this computer for now: {e:#}", s.name));
        }
    });
}

/// Agreed here to a newer version of a connection's part of the Connection Terms (terms.rs): the
/// account's copy says so too, in the background. One not in the account yet carries it when it
/// moves in.
pub fn note_agreed(id: &str) {
    if !crate::account::is_signed_in() || !is_kept(id) {
        return;
    }
    let body = json!({ "kind": "made", "id": id, "terms": super::terms::agreed(id) });
    let _ = std::thread::Builder::new().name("connection-terms-save".into()).spawn(move || {
        if let Err(e) = call("/api/connections/save", Some(body)) {
            crate::logs::append("connectors", &format!("the agreed Connection Terms stay on this computer for now: {e:#}"));
        }
    });
}

/// Asks the service to cancel a sign-in kept in the account, from here (Projord can't read it).
fn cancel_at_service(id: &str) {
    let Some(user) = crate::account::signed_in() else { return };
    let Ok(Some(key)) = key_here(&user.id) else { return };
    if let Ok(Read { tokens: Some(t), .. }) = read_sign_in(id, &user.id, &key) {
        oauth::revoke(&t);
    }
}

/// Disconnecting here (oauth.rs `forget`): a connection kept in the account is cancelled at the
/// service from here, then removed from the account. True when it was in the account.
pub fn remove(id: &str) -> bool {
    if !is_kept(id) {
        return false;
    }
    forget_access(id);
    cancel_at_service(id);
    match call("/api/connections/remove", Some(json!({ "id": id }))) {
        Ok(Some(_)) => set_kept(id, false),
        // Not signed in, or the account didn't answer: still kept there, so the next read
        // (which sees it gone from this computer) removes it.
        Ok(None) | Err(_) => {}
    }
    true
}

/// A connection disconnected elsewhere: dropped from this computer's list, without asking the
/// service to cancel anything.
fn drop_here(id: &str) {
    forget_access(id);
    set_kept(id, false);
    let mut list = super::connected();
    if let Some(i) = list.iter().position(|s| s.id == id) {
        let s = list.remove(i);
        let _ = super::save_list(&list);
        super::forget_tools(id);
        oauth::delete_here(id);
        crate::logs::append("connectors", &format!("{} was disconnected in the Projord account", s.name));
    }
}

// ───────────────────────────── AI keys ─────────────────────────────

/// The AI services whose keys are kept in the account, with the account's id for each.
const AI: [(Provider, &str); 4] =
    [(Provider::Anthropic, "anthropic"), (Provider::OpenAI, "openai"), (Provider::Gemini, "gemini"), (Provider::OpenRouter, "openrouter")];

/// Keys from the account for the window to keep (None: removed in the account).
static AI_CHANGES: Mutex<Vec<(Provider, Option<String>)>> = Mutex::new(Vec::new());
/// Taken by the window and not saved yet: the next read waits, so it doesn't see a key as
/// removed here that's only on its way.
static AI_SAVING: AtomicBool = AtomicBool::new(false);

/// Keys that came from the account (or went from it) since the last call: the window puts them in
/// its settings and saves, then calls [`ai_keys_saved`].
pub fn take_ai_keys() -> Vec<(Provider, Option<String>)> {
    let changes = AI_CHANGES.lock().map(|mut c| std::mem::take(&mut *c)).unwrap_or_default();
    if !changes.is_empty() {
        AI_SAVING.store(true, Ordering::SeqCst);
    }
    changes
}

/// The window saved the keys [`take_ai_keys`] gave it.
pub fn ai_keys_saved() {
    AI_SAVING.store(false, Ordering::SeqCst);
}

/// A key's fingerprint: the first 8 bytes of its SHA-256, so a change shows without keeping it.
fn fingerprint(key: &str) -> String {
    ring::digest::digest(&ring::digest::SHA256, key.as_bytes()).as_ref()[..8].iter().map(|b| format!("{b:02x}")).collect()
}

/// What to do with one AI key, from this computer's key, the account's (its version) and what
/// the account held at the last read.
#[derive(Debug, PartialEq)]
enum AiStep {
    Nothing,
    /// This computer's key goes to the account.
    Upload,
    /// The account's key comes here.
    Fetch,
    /// Removed in the account: removed here.
    RemoveHere,
    /// Removed here: removed from the account.
    RemoveThere,
    /// Gone from both: forget it.
    Forget,
}

fn ai_step(here: Option<&str>, there: Option<i64>, was: Option<&AiKept>) -> AiStep {
    match (here, there, was) {
        (Some(k), Some(v), Some(w)) => {
            if fingerprint(k) != w.fp {
                AiStep::Upload
            } else if v != w.version {
                AiStep::Fetch
            } else {
                AiStep::Nothing
            }
        }
        // Both have one, never compared: this computer's wins (it's the one in use here).
        (Some(_), Some(_), None) => AiStep::Upload,
        (Some(_), None, Some(_)) => AiStep::RemoveHere,
        (Some(_), None, None) => AiStep::Upload,
        (None, Some(_), Some(_)) => AiStep::RemoveThere,
        (None, Some(_), None) => AiStep::Fetch,
        (None, None, Some(_)) => AiStep::Forget,
        (None, None, None) => AiStep::Nothing,
    }
}

/// Brings AI keys in step: this computer's settings, the account's list, and the last read.
fn sync_ai_keys(account: &str, remote: &[Remote], key: &[u8; 32], kept: &mut Kept) {
    if AI_SAVING.load(Ordering::SeqCst) || AI_CHANGES.lock().map(|c| !c.is_empty()).unwrap_or(true) {
        return;
    }
    let cfg = crate::config::Config::load();
    for (p, id) in AI {
        let here = cfg.keys.get(&p).map(|k| k.trim()).filter(|k| !k.is_empty());
        let there = remote.iter().find(|r| r.kind == "ai_key" && r.id == id);
        let step = ai_step(here, there.map(|r| r.sealed_version.unwrap_or(0)), kept.ai.get(id));
        let done = match step {
            AiStep::Nothing => Ok(()),
            AiStep::Upload => upload_ai_key(account, id, here.unwrap_or_default(), key).map(|v| {
                kept.ai.insert(id.into(), AiKept { version: v, fp: fingerprint(here.unwrap_or_default()) });
            }),
            AiStep::Fetch => fetch_ai_key(account, id, key).map(|(k, v)| {
                kept.ai.insert(id.into(), AiKept { version: v, fp: fingerprint(&k) });
                if let Ok(mut c) = AI_CHANGES.lock() {
                    c.push((p, Some(k)));
                }
                crate::logs::append("connectors", &format!("{} key added from the Projord account", p.label()));
            }),
            AiStep::RemoveHere => {
                kept.ai.remove(id);
                if let Ok(mut c) = AI_CHANGES.lock() {
                    c.push((p, None));
                }
                crate::logs::append("connectors", &format!("{} key was removed in the Projord account", p.label()));
                Ok(())
            }
            AiStep::RemoveThere => call("/api/connections/remove", Some(json!({ "id": id }))).map(|_| {
                kept.ai.remove(id);
            }),
            AiStep::Forget => {
                kept.ai.remove(id);
                Ok(())
            }
        };
        if let Err(e) = done {
            crate::logs::append("connectors", &format!("{} key and the Projord account: {e:#}", p.label()));
        }
    }
}

/// Sends a key sealed: its version in the account.
fn upload_ai_key(account: &str, id: &str, k: &str, key: &[u8; 32]) -> Result<i64> {
    let hint: String = k.chars().rev().take(4).collect::<Vec<_>>().into_iter().rev().collect();
    let body = json!({ "kind": "ai_key", "id": id, "hint": hint, "sealed": sealed(key, account, &ai_key_kind(id), &json!({ "key": k }))? });
    let v = call("/api/connections/save", Some(body))?.ok_or_else(|| anyhow!("signed out"))?;
    v["connection"]["sealed_version"].as_i64().ok_or_else(|| anyhow!("the account didn't keep it"))
}

/// The account's key for a service, opened here, with its version.
fn fetch_ai_key(account: &str, id: &str, key: &[u8; 32]) -> Result<(String, i64)> {
    let v = call("/api/connections/sealed", Some(json!({ "id": id })))?.ok_or_else(|| anyhow!("signed out"))?;
    let s = &v["sealed"];
    let c = s["ciphertext"].as_str().ok_or_else(|| anyhow!("nothing sealed"))?;
    let opened = crate::e2e::open_record(key, account, &ai_key_kind(id), c)?;
    let k = opened["key"].as_str().filter(|k| !k.trim().is_empty()).ok_or_else(|| anyhow!("no key in it"))?;
    Ok((k.to_string(), s["version"].as_i64().unwrap_or(0)))
}

// ───────────────────────────── Keeping in step ─────────────────────────────

/// What a read of the account's list means for this computer.
#[derive(Debug, Default, PartialEq)]
pub struct Plan {
    /// Connected on another computer: added here.
    pub add: Vec<Remote>,
    /// Disconnected on the website or another computer: dropped here.
    pub drop: Vec<String>,
    /// Connected here only: moved into the account.
    pub move_in: Vec<String>,
    /// Disconnected here while the account still has it: removed from the account.
    pub remove: Vec<String>,
    /// What the account holds afterwards.
    pub kept: Vec<String>,
}

/// The three-way comparison: the account's list now, this computer's, and what the account held
/// at the last read (`was`).
pub fn plan(remote: &[String], here: &[String], was: &[String]) -> Plan {
    let mut p = Plan::default();
    let has = |v: &[String], id: &str| v.iter().any(|x| x == id);
    for id in remote {
        if has(here, id) {
            p.kept.push(id.clone());
        } else if has(was, id) {
            p.remove.push(id.clone());
        } else {
            p.kept.push(id.clone());
            p.add.push(Remote {
                id: id.clone(),
                kind: String::new(),
                name: String::new(),
                url: None,
                checked: false,
                hint: None,
                sealed_version: None,
            });
        }
    }
    for id in here {
        if has(remote, id) {
            continue;
        }
        if has(was, id) {
            p.drop.push(id.clone());
        } else {
            p.move_in.push(id.clone());
        }
    }
    p
}

/// Reads the account's list and brings this computer in step with it (see the module's notes).
pub fn sync() -> Result<()> {
    let Some(user) = crate::account::signed_in() else { return Ok(()) };
    let Some(remote) = list()? else { return Ok(()) };
    let mut kept = load_kept();
    if kept.account != user.id {
        // Another account signed in: the last one's sign-ins aren't on this computer, so its
        // connections go from the list here. What was connected only here moves to this one.
        let mut list = super::connected();
        list.retain(|s| !kept.ids.contains(&s.id));
        let _ = super::save_list(&list);
        kept = Kept { account: user.id.clone(), ids: vec![], ai: HashMap::new() };
    }

    // Services.
    let services: Vec<&Remote> = remote.iter().filter(|r| r.kind == "service").collect();
    let here = super::connected();
    let was_services: Vec<String> = kept.ids.iter().filter(|i| super::made(i).is_none()).cloned().collect();
    let p = plan(
        &services.iter().map(|r| r.id.clone()).collect::<Vec<_>>(),
        &here.iter().map(|s| s.id.clone()).collect::<Vec<_>>(),
        &was_services,
    );
    // In both, but with a sign-in on this computer the account doesn't have yet (connected again
    // here, and not moved in): this one is newer, so it replaces the account's.
    let newer_here: Vec<String> = p.kept.iter().filter(|id| !was_services.contains(id) && oauth::load(id).is_some()).cloned().collect();
    let mut now_kept: Vec<String> = p.kept.iter().filter(|id| !newer_here.contains(id)).cloned().collect();
    if !p.add.is_empty() {
        let mut list = super::connected();
        for a in &p.add {
            let Some(r) = services.iter().find(|r| r.id == a.id) else { continue };
            let Some(url) = r.url.clone() else { continue };
            list.retain(|s| s.id != r.id);
            list.push(Saved { id: r.id.clone(), name: r.name.clone(), url, checked: r.checked });
            crate::logs::append("connectors", &format!("{} added from the Projord account", r.name));
        }
        let _ = super::save_list(&list);
        // Sealed sign-ins wait for the account's key here: ask for it now, not at first use.
        if p.add.iter().any(|a| services.iter().any(|r| r.id == a.id && r.sealed_version.is_some())) {
            let _ = crate::e2e::account_key(&user.id);
        }
    }
    for id in &p.drop {
        drop_here(id);
    }
    for id in &p.remove {
        forget_access(id);
        cancel_at_service(id);
        if call("/api/connections/remove", Some(json!({ "id": id }))).is_err() {
            now_kept.push(id.clone());
        }
    }
    for id in p.move_in.iter().chain(&newer_here) {
        let Some(s) = here.iter().find(|s| &s.id == id) else { continue };
        match move_in(s) {
            Ok(true) => now_kept.push(id.clone()),
            Ok(false) => {}
            Err(e) => crate::logs::append("connectors", &format!("{} stays on this computer for now: {e:#}", s.name)),
        }
    }

    // Projord's own add-ons: on here and in the account are the same thing.
    let made_remote: Vec<String> = remote.iter().filter(|r| r.kind == "made").map(|r| r.id.clone()).collect();
    // Waiting for "I agree" here counts as here: still connected in the account.
    let waiting = super::terms::waiting();
    let made_here: Vec<String> = super::MADE.iter().filter(|m| super::made_is_on(m.id) || waiting.iter().any(|w| w == m.id)).map(|m| m.id.to_string()).collect();
    let was_made: Vec<String> = kept.ids.iter().filter(|i| super::made(i).is_some()).cloned().collect();
    let m = plan(&made_remote, &made_here, &was_made);
    now_kept.extend(m.kept.iter().cloned());
    for a in &m.add {
        if let Some(made) = super::made(&a.id) {
            // Turned on only once its part of the Connection Terms is agreed to, here or on the
            // computer that connected it (terms.rs).
            let agreed = remote.iter().find(|r| r.id == a.id).and_then(|r| r.hint.as_deref()).and_then(|h| h.parse().ok()).unwrap_or(0);
            if super::terms::from_account(made.id, agreed) {
                super::set_made(made, true);
            }
        }
    }
    for id in &m.drop {
        if let Some(made) = super::made(id) {
            super::terms::set_waiting(made.id, false);
            super::set_made(made, false);
        }
    }
    for id in &m.remove {
        if call("/api/connections/remove", Some(json!({ "id": id }))).is_err() {
            now_kept.push(id.clone());
        }
    }
    for id in &m.move_in {
        match call("/api/connections/save", Some(json!({ "kind": "made", "id": id, "terms": super::terms::agreed(id) }))) {
            Ok(Some(_)) => now_kept.push(id.clone()),
            Ok(None) => {}
            Err(e) => crate::logs::append("connectors", &format!("{id} stays on this computer for now: {e:#}")),
        }
    }

    // AI keys: only with the account's key here (made here when the account has none and there's
    // a key to keep).
    let cfg = crate::config::Config::load();
    let has_local = AI.iter().any(|(p, _)| cfg.keys.get(p).is_some_and(|k| !k.trim().is_empty()));
    let has_remote = remote.iter().any(|r| r.kind == "ai_key");
    if has_local || has_remote || !kept.ai.is_empty() {
        let key = if has_local { crate::e2e::ensure_key(&user.id) } else { key_here(&user.id) };
        match key {
            Ok(Some(k)) => sync_ai_keys(&user.id, &remote, &k, &mut kept),
            Ok(None) => {}
            Err(e) => crate::logs::append("connectors", &format!("AI keys stay on this computer for now: {e:#}")),
        }
    }

    now_kept.sort();
    now_kept.dedup();
    save_kept(&Kept { account: user.id, ids: now_kept, ai: kept.ai });
    Ok(())
}

/// Read the account's list again at the next check, not in 5 minutes (the key just arrived).
static SOON: AtomicBool = AtomicBool::new(false);

pub fn sync_soon() {
    SOON.store(true, Ordering::SeqCst);
}

/// Starts keeping in step: now, whenever someone signs in, and every 5 minutes.
pub fn start() {
    let _ = std::thread::Builder::new().name("connections-sync".into()).spawn(|| {
        let mut last: Option<Instant> = None;
        let mut was_in = false;
        loop {
            let signed_in = crate::account::is_signed_in();
            let due = last.is_none_or(|t| t.elapsed() >= SYNC_EVERY) || (signed_in && !was_in) || SOON.swap(false, Ordering::SeqCst);
            if signed_in && due {
                if let Err(e) = sync() {
                    crate::logs::append("connectors", &format!("reading the Projord account's connections: {e:#}"));
                }
                last = Some(Instant::now());
            }
            was_in = signed_in;
            std::thread::sleep(Duration::from_secs(15));
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ids(v: &[&str]) -> Vec<String> {
        v.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn tells_new_elsewhere_from_removed_elsewhere() {
        // Connected on another computer: added here.
        let p = plan(&ids(&["notion"]), &[], &[]);
        assert_eq!(p.add.iter().map(|r| r.id.as_str()).collect::<Vec<_>>(), ["notion"]);
        assert_eq!(p.kept, ids(&["notion"]));
        // Disconnected on the website: dropped here.
        let p = plan(&[], &ids(&["notion"]), &ids(&["notion"]));
        assert_eq!(p.drop, ids(&["notion"]));
        assert!(p.kept.is_empty() && p.move_in.is_empty());
        // Connected here only (before signing in): moved into the account.
        let p = plan(&[], &ids(&["notion"]), &[]);
        assert_eq!(p.move_in, ids(&["notion"]));
        // Disconnected here while the account was out of reach: removed there.
        let p = plan(&ids(&["notion"]), &[], &ids(&["notion"]));
        assert_eq!(p.remove, ids(&["notion"]));
        assert!(p.add.is_empty() && p.kept.is_empty());
        // In both: nothing to do.
        let p = plan(&ids(&["stripe"]), &ids(&["stripe"]), &ids(&["stripe"]));
        assert_eq!(p, Plan { kept: ids(&["stripe"]), ..Plan::default() });
    }

    #[test]
    fn reads_the_accounts_list() {
        let v = json!([
            { "id": "notion", "kind": "service", "name": "Notion", "url": "https://mcp.notion.com/mcp", "checked": true, "site": "notion.com", "hint": null, "sealed_version": 3 },
            { "id": "ad_skipper", "kind": "made", "name": "Ad Skipper", "url": null, "checked": true, "sealed_version": null },
        ]);
        let r: Vec<Remote> = serde_json::from_value(v).unwrap();
        assert_eq!(r[0].url.as_deref(), Some("https://mcp.notion.com/mcp"));
        assert_eq!(r[0].sealed_version, Some(3));
        assert_eq!(r[1].kind, "made");
        assert_eq!(r[1].url, None);
        assert_eq!(r[1].sealed_version, None);
    }

    #[test]
    fn ai_keys_follow_the_newer_side() {
        let was = AiKept { version: 2, fp: fingerprint("sk-one") };
        // Unchanged on both sides.
        assert_eq!(ai_step(Some("sk-one"), Some(2), Some(&was)), AiStep::Nothing);
        // Changed here: goes up. Changed in the account: comes here.
        assert_eq!(ai_step(Some("sk-two"), Some(2), Some(&was)), AiStep::Upload);
        assert_eq!(ai_step(Some("sk-one"), Some(3), Some(&was)), AiStep::Fetch);
        // Removed on the website: removed here. Removed here: removed from the account.
        assert_eq!(ai_step(Some("sk-one"), None, Some(&was)), AiStep::RemoveHere);
        assert_eq!(ai_step(None, Some(2), Some(&was)), AiStep::RemoveThere);
        // New on one side.
        assert_eq!(ai_step(Some("sk-one"), None, None), AiStep::Upload);
        assert_eq!(ai_step(None, Some(1), None), AiStep::Fetch);
        assert_eq!(ai_step(None, None, Some(&was)), AiStep::Forget);
        // The fingerprint isn't the key.
        assert!(!fingerprint("sk-one").contains("sk-one"));
        assert_eq!(fingerprint("sk-one").len(), 16);
    }

    #[test]
    fn sealed_for_the_account_opens_only_as_its_kind() {
        let key: [u8; 32] = std::array::from_fn(|i| i as u8);
        let a = "11111111-1111-4111-8111-111111111111";
        let t = oauth::Tokens { access: "at-1".into(), refresh: Some("rt-1".into()), client_id: "c".into(), token_url: "https://a.com/t".into(), ..Default::default() };
        let s = sealed(&key, a, &sign_in_kind("notion"), &serde_json::to_value(&t).unwrap()).unwrap();
        assert_eq!(s["key_id"], crate::e2e::key_id(&key));
        let text = s["ciphertext"].as_str().unwrap();
        assert!(!text.contains("rt-1"));
        let read = open_answer(&json!({ "ciphertext": text, "version": 4 }), "notion", a, &key, false);
        assert_eq!(read.tokens.as_ref().map(|t| t.refresh.clone()), Some(Some("rt-1".into())));
        assert_eq!(read.version, 4);
        assert!(open_answer(&json!({ "ciphertext": text, "version": 4 }), "stripe", a, &key, false).tokens.is_none());
    }
}

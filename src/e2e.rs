//! End-to-end encrypted account data, Panoram's side (projord-accounts docs/E2E.md; the same
//! formats as its shared/e2e.js, pinned by the vectors in the tests below and in its
//! `npm run check:wallet`).
//!
//! The account key is made on the person's first device and never reaches Projord in the clear.
//! Panoram keeps its copy in the system's credential store (vault.rs, `e2e-key-<account id>`) and
//! uses it to open what the person sealed elsewhere (Projord Wallet's card nicknames and colours,
//! wallet.rs) and to seal what it keeps in the account: connections' sign-ins and AI keys
//! (connectors/in_account.rs). It gets the key from another of the person's devices by a handoff: a
//! one-time P-256 key pair made here, a code from its public key that the person checks on the
//! device that allows it, and the account key sealed to that public key (ECDH, HKDF-SHA256,
//! AES-256-GCM). The server carries the handoff but can't open it. When the account has no key
//! yet and Panoram has something to seal, it makes the key here, with a recovery code it shows
//! once ([`ensure_key`]).

use anyhow::{anyhow, bail, Result};
use base64::Engine;
use ring::rand::SecureRandom;
use ring::{aead, agreement, digest, hkdf, hmac, rand};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;
use std::time::{Duration, Instant};

const V: &str = "projord-e2e v1";

fn b64(bytes: &[u8]) -> String {
    base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(bytes)
}

fn unb64(text: &str) -> Result<Vec<u8>> {
    base64::engine::general_purpose::URL_SAFE_NO_PAD.decode(text).map_err(|_| anyhow!("not base64url"))
}

/// Crockford's base32 (no I, L, O or U), the first `chars` characters.
fn base32(bytes: &[u8], chars: usize) -> String {
    const B32: &[u8] = b"0123456789ABCDEFGHJKMNPQRSTVWXYZ";
    let (mut out, mut bits, mut value) = (String::new(), 0u32, 0u32);
    for &b in bytes {
        value = (value << 8) | b as u32;
        bits += 8;
        while bits >= 5 && out.len() < chars {
            out.push(B32[((value >> (bits - 5)) & 31) as usize] as char);
            bits -= 5;
        }
        value &= 0xff;
    }
    out
}

fn groups(s: &str) -> String {
    s.as_bytes().chunks(4).map(|c| std::str::from_utf8(c).unwrap_or_default()).collect::<Vec<_>>().join("-")
}

struct Len(usize);
impl hkdf::KeyType for Len {
    fn len(&self) -> usize {
        self.0
    }
}

fn hkdf32(ikm: &[u8], salt: &[u8], info: &str) -> [u8; 32] {
    let mut out = [0u8; 32];
    hkdf::Salt::new(hkdf::HKDF_SHA256, salt)
        .extract(ikm)
        .expand(&[info.as_bytes()], Len(32))
        .and_then(|okm| okm.fill(&mut out))
        .expect("32 bytes is a valid HKDF-SHA256 length");
    out
}

/// Opens `<nonce>.<ciphertext and tag>` (both base64url) with AES-256-GCM.
fn open(key: &[u8; 32], sealed: &str, aad: &str) -> Result<Vec<u8>> {
    let (n, c) = sealed.split_once('.').ok_or_else(|| anyhow!("not sealed"))?;
    let nonce: [u8; 12] = unb64(n)?.try_into().map_err(|_| anyhow!("bad nonce"))?;
    let mut buf = unb64(c)?;
    let k = aead::LessSafeKey::new(aead::UnboundKey::new(&aead::AES_256_GCM, key).map_err(|_| anyhow!("bad key"))?);
    let plain = k
        .open_in_place(aead::Nonce::assume_unique_for_key(nonce), aead::Aad::from(aad.as_bytes()), &mut buf)
        .map_err(|_| anyhow!("this device's key can't open it"))?;
    Ok(plain.to_vec())
}

/// Seals `plain` as `<nonce>.<ciphertext and tag>` (both base64url) with AES-256-GCM.
fn seal(key: &[u8; 32], plain: &[u8], aad: &str, nonce: [u8; 12]) -> String {
    let k = aead::LessSafeKey::new(aead::UnboundKey::new(&aead::AES_256_GCM, key).expect("32 bytes is an AES-256 key"));
    let mut buf = plain.to_vec();
    k.seal_in_place_append_tag(aead::Nonce::assume_unique_for_key(nonce), aead::Aad::from(aad.as_bytes()), &mut buf)
        .expect("sealing in memory doesn't fail");
    format!("{}.{}", b64(&nonce), b64(&buf))
}

fn random<const N: usize>() -> Result<[u8; N]> {
    let mut out = [0u8; N];
    rand::SystemRandom::new().fill(&mut out).map_err(|_| anyhow!("no randomness"))?;
    Ok(out)
}

fn record_key(key: &[u8; 32]) -> [u8; 32] {
    hkdf32(key, &[0u8; 32], &format!("{V} record"))
}

/// The key's id: HMAC-SHA256(key, label), first 16 bytes, base64url. Safe to publish.
pub fn key_id(key: &[u8; 32]) -> String {
    let tag = hmac::sign(&hmac::Key::new(hmac::HMAC_SHA256, key), format!("{V} key-id").as_bytes());
    b64(&tag.as_ref()[..16])
}

/// A record the person sealed (`e2e1.…`), opened as JSON. Bound to the account and its kind.
pub fn open_record(key: &[u8; 32], account_id: &str, kind: &str, sealed: &str) -> Result<serde_json::Value> {
    let body = sealed.strip_prefix("e2e1.").ok_or_else(|| anyhow!("not a sealed record"))?;
    let plain = open(&record_key(key), body, &format!("{V}|record|{account_id}|{kind}"))?;
    Ok(serde_json::from_slice(&plain)?)
}

/// Seals a value (as JSON) for the account: `e2e1.<nonce>.<ciphertext and tag>`, bound to the
/// account and its kind, as the web's `sealRecord` does.
pub fn seal_record(key: &[u8; 32], account_id: &str, kind: &str, value: &serde_json::Value) -> Result<String> {
    Ok(seal_record_with(key, account_id, kind, value, random()?))
}

fn seal_record_with(key: &[u8; 32], account_id: &str, kind: &str, value: &serde_json::Value, nonce: [u8; 12]) -> String {
    let body = serde_json::to_vec(value).unwrap_or_default();
    format!("e2e1.{}", seal(&record_key(key), &body, &format!("{V}|record|{account_id}|{kind}"), nonce))
}

// --- Recovery code ------------------------------------------------------------------------------

/// Crockford's base32 back to bytes (I and L read as 1, O as 0; spaces and dashes ignored).
fn from_base32(text: &str) -> Result<Vec<u8>> {
    const B32: &str = "0123456789ABCDEFGHJKMNPQRSTVWXYZ";
    let (mut out, mut bits, mut value) = (Vec::new(), 0u32, 0u32);
    for ch in text.to_uppercase().chars().filter(|c| !c.is_whitespace() && *c != '-') {
        let ch = match ch {
            'I' | 'L' => '1',
            'O' => '0',
            c => c,
        };
        let i = B32.find(ch).ok_or_else(|| anyhow!("that code isn't right"))? as u32;
        value = (value << 5) | i;
        bits += 5;
        if bits >= 8 {
            out.push(((value >> (bits - 8)) & 0xff) as u8);
            bits -= 8;
        }
        value &= 0xff;
    }
    Ok(out)
}

/// The account key sealed with a recovery code: `e2r1.<nonce>.<ciphertext>`.
fn wrap_for_recovery(key: &[u8; 32], code: &str, account_id: &str, nonce: [u8; 12]) -> Result<String> {
    let raw = from_base32(code)?;
    if raw.len() != 20 {
        bail!("that recovery code isn't right");
    }
    let rk = hkdf32(&raw, format!("{V} recovery").as_bytes(), account_id);
    Ok(format!("e2r1.{}", seal(&rk, key, &format!("{V}|recovery|{account_id}"), nonce)))
}

/// 20 random bytes as 32 characters in eight groups of four, as the web makes them.
fn new_recovery_code() -> Result<String> {
    Ok(groups(&base32(&random::<20>()?, 32)))
}

// --- This device's copy of the key -------------------------------------------------------------

fn vault_name(account_id: &str) -> String {
    format!("e2e-key-{account_id}")
}

/// The account key on this computer, if it has the account's (`expected_id`).
pub fn device_key(account_id: &str, expected_id: &str) -> Option<[u8; 32]> {
    let stored = crate::vault::get(&vault_name(account_id)).ok()??;
    let key: [u8; 32] = unb64(&stored).ok()?.try_into().ok()?;
    (key_id(&key) == expected_id).then_some(key)
}

/// Whether this computer holds a key for an account.
pub fn has_key(account_id: &str) -> bool {
    matches!(crate::vault::get(&vault_name(account_id)), Ok(Some(_)))
}

/// Forgets an account's key, once nothing needs it (one_account.rs `carry`).
pub fn drop_key(account_id: &str) {
    let _ = crate::vault::delete(&vault_name(account_id));
}

fn keep_key(account_id: &str, key: &[u8; 32]) -> Result<()> {
    crate::vault::set(&vault_name(account_id), &b64(key)).map_err(|e| anyhow!("{e}"))
}

// --- Getting the key from another device ---------------------------------------------------------

/// A request for the key, waiting for the person's yes on another device. The one-time private
/// key lives only here, in memory.
pub struct Handoff {
    pub id: String,
    /// What the person checks on the device that allows it: "XXXX-XXXX-XXXX".
    pub code: String,
    public_key: String,
    private: agreement::EphemeralPrivateKey,
}

/// The code for a handoff's public key: the first 60 bits of SHA-256 over a label and the key.
pub fn handoff_code(public_key_b64: &str) -> Result<String> {
    let mut data = format!("{V} handoff code").into_bytes();
    data.push(0);
    data.extend(unb64(public_key_b64)?);
    Ok(groups(&base32(digest::digest(&digest::SHA256, &data).as_ref(), 12)))
}

fn handoff_wrap_key(shared: &[u8], account_id: &str, handoff_id: &str, receiver: &str, sender: &str) -> [u8; 32] {
    hkdf32(shared, handoff_id.as_bytes(), &format!("{V} handoff|{account_id}|{receiver}|{sender}"))
}

/// How a request is going.
#[allow(dead_code)] // `viewed` and the key are there for callers that show them.
pub enum HandoffState {
    Waiting { viewed: bool },
    /// Allowed: the account key, checked and kept in the credential store.
    Done([u8; 32]),
    Denied,
    Ended,
}

fn api(method: &str, path: &str, body: Option<serde_json::Value>) -> Result<serde_json::Value> {
    let token = crate::account::access_token()?.ok_or_else(|| anyhow!("not signed in to a Projord account"))?;
    let url = format!("{}{path}", crate::account::ACCOUNTS_URL);
    crate::gate::check(&url)?;
    let agent: ureq::Agent = crate::net::builder().http_status_as_error(false).timeout_global(Some(std::time::Duration::from_secs(8))).build().into();
    let auth = format!("Bearer {token}");
    // The exact bytes sent, which a Projord session key's proof covers (session_key.rs).
    let bytes = body.as_ref().map(serde_json::to_vec).transpose()?.unwrap_or_default();
    let proof = crate::session_key::proof(if body.is_some() { "POST" } else { "GET" }, &url, &bytes, &token).unwrap_or_default();
    let mut res = match body {
        Some(_) => agent.post(&url).header("authorization", &auth).header(crate::session_key::HEADER, &proof).header("content-type", "application/json").send(&bytes[..]),
        None => agent.get(&url).header("authorization", &auth).header(crate::session_key::HEADER, &proof).call(),
    }
    .map_err(|e| anyhow!("couldn't reach Projord ({e})"))?;
    let status = res.status().as_u16();
    let v: serde_json::Value = res.body_mut().read_json().unwrap_or_default();
    if status >= 400 {
        return Err(Refused {
            code: v["error"]["code"].as_str().unwrap_or("server_error").to_string(),
            message: format!("{} ({method} {path}, HTTP {status})", v["error"]["message"].as_str().unwrap_or("Projord refused it")),
        }
        .into());
    }
    Ok(v)
}

/// Projord's refusal, with its code (`key_exists`, `no_key`...).
#[derive(Debug)]
struct Refused {
    code: String,
    message: String,
}

impl std::fmt::Display for Refused {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for Refused {}

/// Asks the account's other devices for the key. `label` names this computer on their screens.
pub fn start_handoff(label: &str) -> Result<Handoff> {
    let rng = rand::SystemRandom::new();
    let private = agreement::EphemeralPrivateKey::generate(&agreement::ECDH_P256, &rng).map_err(|_| anyhow!("no randomness"))?;
    let public_key = b64(private.compute_public_key().map_err(|_| anyhow!("no public key"))?.as_ref());
    let v = api("POST", "/api/e2e/handoff/start", Some(serde_json::json!({ "public_key": public_key, "label": label })))?;
    let id = v["id"].as_str().ok_or_else(|| anyhow!("no handoff id"))?.to_string();
    Ok(Handoff { code: handoff_code(&public_key)?, id, public_key, private })
}

/// Where the request is. Allowed, the key is opened, checked against the account's key id and
/// kept; the request is used up either way, so this takes it.
pub fn poll_handoff(h: Handoff, account_id: &str) -> Result<(HandoffState, Option<Handoff>)> {
    let v = api("GET", &format!("/api/e2e/handoff?id={}", h.id), None)?;
    match v["status"].as_str() {
        Some("waiting") => Ok((HandoffState::Waiting { viewed: v["viewed"].as_bool().unwrap_or(false) }, Some(h))),
        Some("answered") => {
            let key = finish_handoff(h, account_id, &v)?;
            keep_key(account_id, &key)?;
            Ok((HandoffState::Done(key), None))
        }
        Some("denied") => Ok((HandoffState::Denied, None)),
        _ => Ok((HandoffState::Ended, None)),
    }
}

/// Opens an answered handoff (`sender_public_key`, `wrapped`, `key_id`).
fn finish_handoff(h: Handoff, account_id: &str, answer: &serde_json::Value) -> Result<[u8; 32]> {
    let sender = answer["sender_public_key"].as_str().ok_or_else(|| anyhow!("no sender key"))?;
    let wrapped = answer["wrapped"].as_str().and_then(|w| w.strip_prefix("e2h1.")).ok_or_else(|| anyhow!("not a handoff"))?;
    let expected = answer["key_id"].as_str().unwrap_or_default();
    let peer = agreement::UnparsedPublicKey::new(&agreement::ECDH_P256, unb64(sender)?);
    let shared = agreement::agree_ephemeral(h.private, &peer, |s| s.to_vec()).map_err(|_| anyhow!("bad sender key"))?;
    let wrap = handoff_wrap_key(&shared, account_id, &h.id, &h.public_key, sender);
    let key: [u8; 32] = open(&wrap, wrapped, &format!("{V}|handoff|{account_id}|{}", h.id))?.try_into().map_err(|_| anyhow!("not a key"))?;
    if key_id(&key) != expected {
        bail!("that isn't this account's key");
    }
    Ok(key)
}

// --- The account's key on this computer ----------------------------------------------------------

/// Where the account's key is, as far as this computer can tell.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum AccountKey {
    /// Here: sealing and opening work.
    Here([u8; 32]),
    /// The account has a key, and this computer doesn't have it yet: a handoff brings it.
    Elsewhere,
    /// The account has no key yet.
    None,
}

/// The account's key id, read from Projord: account id → (key id or none, when read).
static KEY_ID: Mutex<Option<(String, Option<String>, Instant)>> = Mutex::new(None);
/// How long the key id read from Projord is trusted before it's read again.
const KEY_ID_KEPT: Duration = Duration::from_secs(300);

/// The account's key id, from memory while it's fresh, else from Projord.
fn account_key_id(account_id: &str) -> Result<Option<String>> {
    if let Some((a, id, at)) = KEY_ID.lock().ok().and_then(|k| k.clone()) {
        if a == account_id && at.elapsed() < KEY_ID_KEPT {
            return Ok(id);
        }
    }
    let v = api("GET", "/api/e2e", None)?;
    let id = v["key"]["id"].as_str().map(str::to_string);
    if let Ok(mut k) = KEY_ID.lock() {
        *k = Some((account_id.to_string(), id.clone(), Instant::now()));
    }
    Ok(id)
}

/// Forgets the key id read from Projord (it changed on another device, or a handoff finished).
pub fn forget_key_id() {
    if let Ok(mut k) = KEY_ID.lock() {
        *k = None;
    }
}

/// Where the account's key is. Without it here, a handoff is asked for ([`ask_for_key`]).
pub fn account_key(account_id: &str) -> Result<AccountKey> {
    let Some(id) = account_key_id(account_id)? else { return Ok(AccountKey::None) };
    Ok(match device_key(account_id, &id) {
        Some(k) => AccountKey::Here(k),
        None => {
            ask_for_key(account_id);
            AccountKey::Elsewhere
        }
    })
}

/// The account's key here, making it first when the account has none (with a recovery code,
/// shown once). None: the account's key is on another device, and a handoff was asked for.
pub fn ensure_key(account_id: &str) -> Result<Option<[u8; 32]>> {
    match account_key(account_id)? {
        AccountKey::Here(k) => Ok(Some(k)),
        AccountKey::Elsewhere => Ok(None),
        AccountKey::None => make_first_key(account_id),
    }
}

/// Makes the account's first key here: kept in the credential store, its id and the copy sealed
/// with a new recovery code sent to Projord, and the code shown and said once.
fn make_first_key(account_id: &str) -> Result<Option<[u8; 32]>> {
    let key: [u8; 32] = random()?;
    let code = new_recovery_code()?;
    let wrap = wrap_for_recovery(&key, &code, account_id, random()?)?;
    // Kept before Projord knows of it, so a key Projord has is never missing here.
    keep_key(account_id, &key)?;
    match api("POST", "/api/e2e/key", Some(serde_json::json!({ "key_id": key_id(&key), "recovery_wrap": wrap }))) {
        Ok(_) => {}
        Err(e) if e.downcast_ref::<Refused>().is_some_and(|r| r.code == "key_exists") => {
            // Another device made one first: that's the account's.
            forget_key_id();
            return Ok(match account_key(account_id)? {
                AccountKey::Here(k) => Some(k),
                _ => None,
            });
        }
        Err(e) => return Err(e),
    }
    forget_key_id();
    crate::logs::append("e2e", "made the Projord account's key on this computer");
    tell(Line::Recovery(code));
    Ok(Some(key))
}

// --- Asking another device for the key ------------------------------------------------------------

/// A handoff is running.
static ASKING: AtomicBool = AtomicBool::new(false);
/// When the last one started: another isn't started (or announced) within [`ASK_AGAIN`].
static ASKED_AT: Mutex<Option<Instant>> = Mutex::new(None);
const ASK_AGAIN: Duration = Duration::from_secs(30 * 60);
/// A handoff's status is read this often while it waits (Projord allows 60 a minute).
const POLL: Duration = Duration::from_secs(5);

/// This computer's name on the device that allows it.
fn device_label() -> String {
    let name = std::env::var("COMPUTERNAME").or_else(|_| std::env::var("HOSTNAME")).unwrap_or_default();
    let name: String = name.chars().filter(|c| !c.is_control()).take(60).collect();
    if name.trim().is_empty() {
        "Panoram".into()
    } else {
        format!("Panoram on {}", name.trim())
    }
}

/// Asks the account's other devices for the key, in the background: shows the code and says how
/// to allow it, then waits for the answer. Once at a time, and not again within half an hour.
pub fn ask_for_key(account_id: &str) {
    if cfg!(test) || ASKING.swap(true, Ordering::SeqCst) {
        return;
    }
    let recent = ASKED_AT.lock().ok().and_then(|a| *a).is_some_and(|t| t.elapsed() < ASK_AGAIN);
    if recent {
        ASKING.store(false, Ordering::SeqCst);
        return;
    }
    if let Ok(mut a) = ASKED_AT.lock() {
        *a = Some(Instant::now());
    }
    let account_id = account_id.to_string();
    let spawned = std::thread::Builder::new().name("e2e-handoff".into()).spawn(move || {
        if let Err(e) = run_handoff(&account_id) {
            crate::logs::append("e2e", &format!("asking for the Projord key: {e:#}"));
        }
        ASKING.store(false, Ordering::SeqCst);
    });
    if spawned.is_err() {
        ASKING.store(false, Ordering::SeqCst);
    }
}

fn run_handoff(account_id: &str) -> Result<()> {
    let mut h = start_handoff(&device_label())?;
    tell(Line::Waiting(h.code.clone()));
    loop {
        std::thread::sleep(POLL);
        let (state, rest) = poll_handoff(h, account_id)?;
        match state {
            HandoffState::Waiting { .. } => h = rest.ok_or_else(|| anyhow!("the request went"))?,
            HandoffState::Done(_) => {
                forget_key_id();
                crate::logs::append("e2e", "got the Projord account's key from another device");
                // Connections waiting for it are read again now.
                crate::connectors::in_account::sync_soon();
                return Ok(());
            }
            HandoffState::Denied => {
                crate::logs::append("e2e", "the request for the Projord key was turned down");
                return Ok(());
            }
            HandoffState::Ended => return Ok(()),
        }
    }
}

// --- Telling the person ---------------------------------------------------------------------------

/// What Pano says about the key, or about this computer's account.
#[derive(Debug, Clone, PartialEq)]
enum Line {
    /// The account's first key was made here: its recovery code, shown once.
    Recovery(String),
    /// Connections wait for the key: the handoff's code, to check on the device that allows it.
    Waiting(String),
    /// This computer moved to another account (one_account.rs).
    Account(String),
}

/// Said when the account's first key is made here. The code shows under it.
pub const RECOVERY_LINE: &str =
    "Your connections are now locked so only your devices can read them. Keep this recovery code somewhere safe. It's shown once.";
/// Said when connections in the account wait for the key on this computer. The code shows under it.
pub const WAITING_LINE: &str =
    "To use your connections here, open wallet.projord.com on a device that has your key, and allow this code.";

impl Line {
    fn said(&self) -> &str {
        match self {
            Line::Account(line) => line,
            Line::Recovery(_) => RECOVERY_LINE,
            Line::Waiting(_) => WAITING_LINE,
        }
    }

    fn shown(&self) -> String {
        match self {
            Line::Account(line) => line.clone(),
            Line::Recovery(code) | Line::Waiting(code) => format!("{}\n{code}", self.said()),
        }
    }
}

/// Lines waiting for a quiet moment.
static WAITING: Mutex<Vec<Line>> = Mutex::new(Vec::new());
/// Where to show and say them: the latest engine's.
static VOICE: Mutex<Option<(crate::ui_state::UiHandle, crate::voice::Speak)>> = Mutex::new(None);
static TELLER: AtomicBool = AtomicBool::new(false);

fn tell(line: Line) {
    if let Ok(mut w) = WAITING.lock() {
        // A newer handoff's code replaces an older one's.
        if matches!(line, Line::Waiting(_)) {
            w.retain(|l| !matches!(l, Line::Waiting(_)));
        }
        w.push(line);
    }
    // Said now if Panoram is already quiet; else at its next quiet moment.
    if TELLER.load(Ordering::SeqCst) {
        crate::moments::quiet();
    }
}

/// Says that this computer moved to another account, at the next quiet moment.
pub fn say_soon(line: String) {
    tell(Line::Account(line));
}

/// Called with the engine's voice (engine.rs, at start): lines about the key are shown and said
/// at the next quiet moment (moments.rs), not while busy, speaking or with a question up.
pub fn set_voice(ui: &crate::ui_state::UiHandle, speak: &crate::voice::Speak) {
    if let Ok(mut v) = VOICE.lock() {
        *v = Some((ui.clone(), speak.clone()));
    }
    if !TELLER.swap(true, Ordering::SeqCst) {
        crate::moments::on_quiet(say_waiting);
    }
}

/// At a quiet moment: shows and says the oldest waiting line, if nothing else is going on.
fn say_waiting() {
    if WAITING.lock().map(|w| w.is_empty()).unwrap_or(true) || crate::voice::speaking_now() {
        return;
    }
    let Some((ui, speak)) = VOICE.lock().ok().and_then(|v| v.clone()) else { return };
    let shown = ui.captions().get_full();
    if ui.captions().is_busy() || shown.pinned || shown.tone == crate::ui_state::Tone::Confirm {
        return;
    }
    let Some(line) = WAITING.lock().ok().and_then(|mut w| (!w.is_empty()).then(|| w.remove(0))) else { return };
    ui.message(line.shown());
    let _ = speak.send(line.said().to_string());
}

#[cfg(test)]
mod tests {
    use super::*;

    const A: &str = "11111111-1111-4111-8111-111111111111";
    const HANDOFF: &str = "33333333-3333-4333-8333-333333333333";

    fn fixed_key() -> [u8; 32] {
        std::array::from_fn(|i| i as u8)
    }

    // The same vectors as projord-accounts scripts/wallet-check.mjs ("pinned").
    #[test]
    fn reads_what_the_web_sealed() {
        let key = fixed_key();
        assert_eq!(key_id(&key), "_-3NGR1Z32opFUQDHjbAgg");
        let sealed = "e2e1.ZGVmZ2hpamtsbW5v.GnMpH__ZaOm4v352sSfUof4M9QEMfZtks0j2n2ZjTM1W-fFMsvEKKW4vFRZuSXV9401lB3EHBTSGGlcX3o2N-7hHqK3ovTlEEW4kCBjwVlXdU8MlSKDx2SdTItP4IzhXPXpy";
        let v = open_record(&key, A, "wallet", sealed).unwrap();
        assert_eq!(v["cards"]["pm_123"]["nickname"], "Travel");
        assert_eq!(v["cards"]["pm_123"]["finish"], "gold");
        assert!(open_record(&key, "22222222-2222-4222-8222-222222222222", "wallet", sealed).is_err(), "another account");
        assert!(open_record(&key, A, "notes", sealed).is_err(), "another kind");
        assert!(open_record(&[9; 32], A, "wallet", sealed).is_err(), "another key");
    }

    #[test]
    fn the_handoff_matches_the_web() {
        let public: Vec<u8> = (0..65u8).map(|i| if i == 0 { 4 } else { i }).collect();
        let public = b64(&public);
        assert_eq!(handoff_code(&public).unwrap(), "VVCN-DG7D-AZCV");
        let shared: Vec<u8> = (0..32u8).map(|i| 200 - i).collect();
        assert_eq!(b64(&handoff_wrap_key(&shared, A, HANDOFF, &public, &public)), "QdJDy03APpC5lawmyCbwZt7uLGCOZsaTNaXIWPMrQOw");
    }

    #[test]
    fn a_handoff_opens_only_here() {
        // The approving side, done here as the web does it, against this device's one-time key.
        let rng = rand::SystemRandom::new();
        let mine = agreement::EphemeralPrivateKey::generate(&agreement::ECDH_P256, &rng).unwrap();
        let public = b64(mine.compute_public_key().unwrap().as_ref());
        let h = Handoff { id: HANDOFF.into(), code: handoff_code(&public).unwrap(), public_key: public.clone(), private: mine };
        let sender = agreement::EphemeralPrivateKey::generate(&agreement::ECDH_P256, &rng).unwrap();
        let sender_public = b64(sender.compute_public_key().unwrap().as_ref());
        let peer = agreement::UnparsedPublicKey::new(&agreement::ECDH_P256, unb64(&public).unwrap());
        let shared = agreement::agree_ephemeral(sender, &peer, |s| s.to_vec()).unwrap();
        let wrap = handoff_wrap_key(&shared, A, HANDOFF, &public, &sender_public);
        let k = aead::LessSafeKey::new(aead::UnboundKey::new(&aead::AES_256_GCM, &wrap).unwrap());
        let mut buf = fixed_key().to_vec();
        let nonce = [7u8; 12];
        k.seal_in_place_append_tag(aead::Nonce::assume_unique_for_key(nonce), aead::Aad::from(format!("{V}|handoff|{A}|{HANDOFF}").as_bytes()), &mut buf).unwrap();
        let answer = serde_json::json!({ "sender_public_key": sender_public, "wrapped": format!("e2h1.{}.{}", b64(&nonce), b64(&buf)), "key_id": key_id(&fixed_key()) });
        assert_eq!(finish_handoff(h, A, &answer).unwrap(), fixed_key());
    }

    #[test]
    fn keeps_the_key_only_when_it_is_the_accounts() {
        crate::vault::reset_session();
        keep_key(A, &fixed_key()).unwrap();
        assert_eq!(device_key(A, &key_id(&fixed_key())), Some(fixed_key()));
        assert_eq!(device_key(A, "another-key-id-xxxxxxx"), None);
    }

    #[test]
    fn seals_what_the_web_opens() {
        // The same vector as projord-accounts scripts/wallet-check.mjs (`ai_key_record`).
        let nonce: [u8; 12] = std::array::from_fn(|i| 100 + i as u8);
        let v = serde_json::json!({ "key": "sk-test-1234" });
        let sealed = seal_record_with(&fixed_key(), A, "ai_key.openai", &v, nonce);
        assert_eq!(sealed, "e2e1.ZGVmZ2hpamtsbW5v.GnM0WLzKfumotSFmp3aa9-1Oq2ofMibtaqSJKLafhjeL1PdFcII");
        assert_eq!(open_record(&fixed_key(), A, "ai_key.openai", &sealed).unwrap(), v);
        let fresh = seal_record(&fixed_key(), A, "connection.notion", &v).unwrap();
        assert_ne!(fresh, seal_record(&fixed_key(), A, "connection.notion", &v).unwrap(), "a new nonce each time");
        assert!(open_record(&fixed_key(), A, "connection.stripe", &fresh).is_err(), "another connection");
    }

    #[test]
    fn recovery_matches_the_web() {
        let nonce: [u8; 12] = std::array::from_fn(|i| 100 + i as u8);
        let wrap = wrap_for_recovery(&fixed_key(), "0123-4567-89AB-CDEF-GHJK-MNPQ-RSTV-WXYZ", A, nonce).unwrap();
        assert_eq!(wrap, "e2r1.ZGVmZ2hpamtsbW5v.QSAK1iONmudv7g5NDF7jFUsPYjvaPy1ftfeMaig6TRJ8JjuLDIsmC2qqv8GQKj3D");
        let code = new_recovery_code().unwrap();
        assert_eq!(code.len(), 39);
        assert_eq!(from_base32(&code).unwrap().len(), 20);
        assert!(wrap_for_recovery(&fixed_key(), "ABCD", A, nonce).is_err());
    }

    /// Spoken lines: plain, no dashes, and they don't tell people the exact words to say.
    #[test]
    fn key_lines_are_plain() {
        for l in [RECOVERY_LINE, WAITING_LINE] {
            for w in ["\u{2014}", "\"", "\u{201c}"] {
                assert!(!l.contains(w), "{l}");
            }
        }
        assert!(Line::Waiting("VVCN-DG7D-AZCV".into()).shown().ends_with("\nVVCN-DG7D-AZCV"));
    }
}
